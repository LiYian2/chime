//! On-demand local companion artwork and animation.
use chime_core::{discover_petdex_packs, PetAction, PetPack};
use cpui::{Bitmap, Waker};
use image_webp::WebPDecoder;
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

#[cfg(test)]
mod tests;

const WIDTH: usize = 192;
const HEIGHT: usize = 208;
const STRIDE: usize = WIDTH * 8 * 4;
const DAMAGED: &str = "精灵表已损坏或不是 WebP 文件";
const TOO_LARGE: &str = "精灵表文件超过 16 MiB";
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const LOAD_FAILED: &str = "角色加载失败，请刷新后重试";

struct Sheet {
    rows: [Vec<Bitmap>; PetAction::ROWS.len()],
}
impl Sheet {
    fn read(path: &Path) -> Result<Self, &'static str> {
        let meta = path.symlink_metadata().map_err(|_| LOAD_FAILED)?;
        if !meta.is_file() {
            return Err(LOAD_FAILED);
        }
        if meta.len() > MAX_BYTES {
            return Err(TOO_LARGE);
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        File::open(path)
            .map_err(|_| LOAD_FAILED)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| LOAD_FAILED)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(TOO_LARGE);
        }
        Self::decode(bytes)
    }

    fn decode(bytes: Vec<u8>) -> Result<Self, &'static str> {
        // Some decoders accept a truncated RIFF container. Require the declared
        // file size to match the bytes read before parsing any image payload.
        if bytes.len() < 20 || bytes[4..8] != ((bytes.len() - 8) as u32).to_le_bytes() {
            return Err(DAMAGED);
        }
        let mut decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(|_| DAMAGED)?;
        let (w, h) = decoder.dimensions();
        if !matches!((w, h), (1536, 1872 | 2288)) {
            return Err("精灵表需要 1536 × 1872 或 1536 × 2288 像素");
        }
        if decoder.is_animated() || !decoder.has_alpha() {
            return Err("请选择带透明通道的单张 WebP 精灵表");
        }
        // One flat RGBA decode. CPUI images cannot reference subregions, so
        // keep just the populated cells as shared bitmaps and drop the atlas.
        let mut rgba = vec![0; STRIDE * h as usize];
        decoder.read_image(&mut rgba).map_err(|_| DAMAGED)?;
        drop(decoder);
        let mut rows: [Vec<Bitmap>; PetAction::ROWS.len()] = Default::default();
        for action in PetAction::ROWS {
            let row = action.petdex_row();
            for col in 0..action.frame_durations_ms().len() {
                let mut cell = Vec::with_capacity(WIDTH * HEIGHT * 4);
                for y in row * HEIGHT..(row + 1) * HEIGHT {
                    let start = y * STRIDE + col * WIDTH * 4;
                    cell.extend_from_slice(&rgba[start..start + WIDTH * 4]);
                }
                let bitmap = if cell.as_chunks::<4>().0.iter().any(|p| p[3] != 0) {
                    Bitmap::from_rgba(WIDTH as u32, HEIGHT as u32, cell).ok_or(DAMAGED)?
                } else {
                    // Incomplete packs can leave a pose or even a whole row blank.
                    rows[row]
                        .last()
                        .or_else(|| rows[0].first())
                        .ok_or("精灵表首帧为空")?
                        .clone()
                };
                rows[row].push(bitmap);
            }
        }
        Ok(Self { rows })
    }

    fn frame(&self, action: PetAction, column: usize) -> &Bitmap {
        &self.rows[action.petdex_row()][column]
    }
}

#[derive(Default)]
struct Motion {
    last_input: Option<PetAction>,
    playing: Option<PetAction>,
    since: Duration,
    hovered: bool,
}
impl Motion {
    fn pose(&mut self, now: Duration, mut input: PetAction) -> (PetAction, usize, Duration) {
        use PetAction::*;
        if self.hovered && input == Idle {
            input = Wave;
        }
        let changed = self.last_input.replace(input) != Some(input);
        if self.playing.is_none() || (changed && input != Idle) {
            self.playing = Some(input);
            self.since = now;
        }
        let mut action = self.playing.unwrap_or(Idle);
        let mut elapsed = now.saturating_sub(self.since).as_millis() as u64;
        let cycle: u64 = action.frame_durations_ms().iter().sum();
        // Finish a brief gesture, then rest even if an alarm stays unacknowledged.
        let running = matches!(action, RunRight | RunLeft) && input == action;
        if action != Idle && !running && elapsed >= cycle {
            self.playing = Some(Idle);
            self.since += Duration::from_millis(cycle);
            elapsed -= cycle;
            action = Idle;
        }
        // Sample absolute elapsed time to skip missed frames after system sleep.
        let frames = action.frame_durations_ms();
        elapsed %= frames.iter().sum::<u64>();
        for (column, &ms) in frames.iter().enumerate() {
            if elapsed < ms {
                return (action, column, Duration::from_millis(ms - elapsed));
            }
            elapsed -= ms;
        }
        unreachable!("every PetAction has a nonempty cycle")
    }
}

struct Loaded {
    packs: Vec<PetPack>,
    sheet: Result<Option<Sheet>, &'static str>,
}
impl Loaded {
    fn failed() -> Self {
        Self {
            packs: vec![],
            sheet: Err(LOAD_FAILED),
        }
    }

    fn load(roots: &[PathBuf], selected: Option<&str>) -> Self {
        let packs = discover_petdex_packs(roots);
        let sheet = selected
            .map(|id| {
                let pack = packs
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or("未找到所选角色包")?;
                Sheet::read(&pack.spritesheet_path)
            })
            .transpose();
        Self { packs, sheet }
    }
}

#[derive(Default)]
pub(super) struct Companion {
    roots: Vec<PathBuf>,
    selected: Option<String>,
    catalog: Option<Vec<PetPack>>,
    sheet: Option<Sheet>,
    error: Option<&'static str>,
    worker: Option<Receiver<Loaded>>,
    pending: bool,
    motion: Motion,
}
impl Companion {
    pub fn new(home: Option<PathBuf>) -> Self {
        let roots = home
            .map(|h| vec![h.join(".petdex/pets"), h.join(".codex/pets")])
            .unwrap_or_default();
        Self {
            roots,
            ..Self::default()
        }
    }

    pub fn loading(&self) -> bool {
        self.pending || self.worker.is_some()
    }

    pub fn error(&self) -> Option<&'static str> {
        self.error
    }

    pub fn take_catalog(&mut self) -> Option<Vec<PetPack>> {
        self.catalog.take()
    }

    pub fn refresh(&mut self) {
        self.pending = true;
        self.sheet = None;
        self.error = None;
        self.motion = Motion::default();
    }

    pub fn hover(&mut self, over: bool) -> bool {
        let entered = over && !self.motion.hovered;
        self.motion.hovered = over;
        entered && self.sheet.is_some()
    }

    pub fn frame(
        &mut self,
        now: Duration,
        input: PetAction,
        paused: bool,
    ) -> Option<(&Bitmap, Option<Duration>)> {
        let sheet = self.sheet.as_ref()?;
        if paused {
            self.motion = Motion::default();
            return Some((sheet.frame(PetAction::Idle, 0), None));
        }
        let (action, column, delay) = self.motion.pose(now, input);
        Some((sheet.frame(action, column), Some(delay)))
    }

    // Called on regular app events and on worker completion. A single in-flight
    // decode bounds peak memory even if several selections arrive back to back.
    pub fn tick(&mut self, selected: Option<&str>, waker: Waker) {
        if selected != self.selected.as_deref() {
            self.selected = selected.map(str::to_owned);
            self.refresh();
            self.pending = selected.is_some();
        }
        if let Some(worker) = &self.worker {
            let loaded = match worker.try_recv() {
                Ok(loaded) => loaded,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Loaded::failed(),
            };
            self.worker = None;
            if !self.pending {
                self.catalog = Some(loaded.packs);
                if selected.is_some() {
                    match loaded.sheet {
                        Ok(sheet) => self.sheet = sheet,
                        Err(msg) => self.error = Some(msg),
                    }
                }
            }
        }
        if !std::mem::take(&mut self.pending) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let roots = self.roots.clone();
        let id = self.selected.clone();
        let job = std::thread::Builder::new()
            .name("chime-pet".into())
            .spawn(move || {
                let loaded = std::panic::catch_unwind(|| Loaded::load(&roots, id.as_deref()))
                    .unwrap_or_else(|_| Loaded::failed());
                if tx.send(loaded).is_ok() {
                    waker.wake();
                }
            });
        if job.is_ok() {
            self.worker = Some(rx);
        } else {
            self.catalog = Some(vec![]);
            self.error = Some(LOAD_FAILED);
        }
    }
}
