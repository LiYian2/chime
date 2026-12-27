use super::*;
use chime_core::PetAction;
use image_webp::{ColorType, WebPEncoder};
use std::{fs, time::Duration};

fn pack(home: &std::path::Path, id: &str, sheet: &[u8]) {
    let folder = home.join(".petdex/pets").join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("pet.json"), "{}").unwrap();
    fs::write(folder.join("spritesheet.webp"), sheet).unwrap();
}

#[test]
fn switching_discards_a_stale_success_and_static_never_restarts_a_loader() {
    let home = tempfile::tempdir().unwrap();
    pack(home.path(), "cat", &synthetic_sheet(9));
    pack(home.path(), "dog", b"broken");
    let mut pet = Companion::new(Some(home.path().to_owned()));
    let (wake_tx, wake_rx) = std::sync::mpsc::channel();
    let waker = cpui::Waker::new(move || {
        wake_tx.send(std::thread::current().id()).unwrap();
    });
    let wait = || {
        assert_ne!(
            wake_rx.recv_timeout(Duration::from_secs(15)).unwrap(),
            std::thread::current().id()
        )
    };
    pet.tick(Some("cat"), waker.clone());
    assert!(pet.loading());
    assert!(pet.sheet.is_none());
    wait();
    // First result is ready just as a different selection arrives.
    pet.tick(Some("dog"), waker.clone());
    assert!(pet.sheet.is_none());
    assert!(pet.loading());
    wait();
    pet.tick(Some("dog"), waker.clone());
    assert!(pet.error().is_some());
    assert!(pet.sheet.is_none());
    assert_eq!(pet.take_catalog().unwrap().len(), 2);
    pet.tick(Some("dog"), waker.clone());
    assert!(!pet.loading(), "broken packs must not retry every frame");
    pet.tick(Some("cat"), waker.clone());
    wait();
    pet.tick(Some("cat"), waker.clone());
    assert!(pet.sheet.is_some());
    assert!(pet.error().is_none());
    pet.tick(None, waker.clone());
    pet.tick(None, waker);
    assert!(pet.sheet.is_none());
    assert!(!pet.loading());
}

#[test]
fn discovery_is_metadata_only_and_refresh_recovers_a_repaired_codex_pack() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".codex/pets/local");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pet.json"),
        r#"{"id":"demo","displayName":"Demo"}"#,
    )
    .unwrap();
    let path = dir.join("spritesheet.webp");
    fs::write(&path, b"unreadable").unwrap();
    let mut pet = Companion::new(Some(home.path().to_owned()));
    let (tx, rx) = std::sync::mpsc::channel();
    let waker = Waker::new(move || tx.send(()).unwrap());
    let run = |pet: &mut Companion, role: Option<&str>| {
        pet.tick(role, waker.clone());
        rx.recv_timeout(Duration::from_secs(15)).unwrap();
        pet.tick(role, waker.clone());
        assert!(!pet.loading());
    };
    pet.refresh();
    run(&mut pet, None);
    assert_eq!(pet.take_catalog().unwrap()[0].display_name, "Demo");
    assert!(pet.error().is_none());
    assert!(pet.sheet.is_none());
    run(&mut pet, Some("demo"));
    assert_eq!(pet.error(), Some(DAMAGED));
    fs::write(path, synthetic_sheet(9)).unwrap();
    pet.refresh();
    run(&mut pet, Some("demo"));
    assert!(pet.error().is_none());
    assert!(pet.frame(Duration::ZERO, PetAction::Idle, false).is_some());
}

fn synthetic_sheet(rows: usize) -> Vec<u8> {
    let width = 8 * 192;
    let height = rows * 208;
    let mut pixels = vec![0; width * height * 4];
    for row in 0..rows {
        for col in 0..8 {
            for (x, y) in [(0, 0), (191, 207)] {
                let i = ((row * 208 + y) * width + col * 192 + x) * 4;
                pixels[i..i + 4].copy_from_slice(&[row as u8, col as u8, x as u8, 255]);
            }
        }
    }
    webp(&pixels, width, height)
}

fn webp(pixels: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    WebPEncoder::new(&mut bytes)
        .encode(pixels, width as u32, height as u32, ColorType::Rgba8)
        .unwrap();
    bytes
}

#[test]
fn damaged_or_empty_sheets_fail_and_unpainted_frames_do_not_flicker() {
    assert!(Sheet::decode(b"broken".to_vec()).is_err());
    assert!(Sheet::decode(webp(&[255, 0, 0, 150], 1, 1)).is_err());
    let mut pixels = vec![0; 1536 * 1872 * 4];
    assert!(Sheet::decode(webp(&pixels, 1536, 1872)).is_err());
    pixels[3] = 180;
    let sheet = Sheet::decode(webp(&pixels, 1536, 1872)).unwrap();
    let idle = sheet.frame(PetAction::Idle, 0).rgba();
    assert_eq!(idle[3], 180);
    assert!(std::ptr::eq(idle, sheet.frame(PetAction::Idle, 5).rgba()));
    assert!(std::ptr::eq(idle, sheet.frame(PetAction::Review, 2).rgba()));
}

#[test]
fn loader_rejects_oversize_files_and_invalid_container_lengths() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spritesheet.webp");
    fs::File::create(&path)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    assert_eq!(Sheet::read(&path).err(), Some(TOO_LARGE));
    let mut bytes = synthetic_sheet(9);
    bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Sheet::decode(bytes).is_err());
}

#[test]
fn atlas_keeps_only_used_cells_and_shares_the_same_pixels_between_draws() {
    for rows in [9, 11] {
        let sheet = Sheet::decode(synthetic_sheet(rows)).unwrap();
        let mut retained = 0;
        for (r, action) in PetAction::ROWS.into_iter().enumerate() {
            for c in 0..action.frame_durations_ms().len() {
                let image = sheet.frame(action, c);
                let pixels = image.rgba();
                assert_eq!(image.size(), (192, 208));
                assert_eq!(&pixels[..4], [r as u8, c as u8, 0, 255]);
                assert_eq!(&pixels[pixels.len() - 4..], [r as u8, c as u8, 191, 255]);
                assert!(std::ptr::eq(pixels, sheet.frame(action, c).rgba()));
                retained += pixels.len();
            }
        }
        assert_eq!(retained, 57 * 192 * 208 * 4);
    }
}

#[test]
fn playback_skips_late_frames_rests_after_one_alert_and_stops_waking_on_pause() {
    let mut pet = Companion {
        sheet: Some(Sheet::decode(synthetic_sheet(9)).unwrap()),
        ..Companion::default()
    };
    let mut draw = |ms, action, paused| {
        let (bitmap, next) = pet
            .frame(Duration::from_millis(ms), action, paused)
            .unwrap();
        (
            bitmap.rgba()[0],
            bitmap.rgba()[1],
            next.map(|d| d.as_millis()),
        )
    };
    use PetAction::*;
    assert_eq!(draw(0, Idle, false), (0, 0, Some(1680)));
    assert_eq!(draw(1679, Idle, false), (0, 0, Some(1)));
    assert_eq!(draw(1680, Idle, false), (0, 1, Some(660)));
    assert_eq!(draw(2000, AlertTodo, false), (5, 0, Some(140)));
    assert_eq!(draw(2980, AlertTodo, false), (5, 7, Some(240)));
    assert_eq!(draw(3220, AlertTodo, false), (0, 0, Some(1680)));
    assert_eq!(draw(9900, AlertTodo, false), (0, 0, Some(1600)));
    assert_eq!(draw(10000, Happy, false), (4, 0, Some(140)));
    assert_eq!(draw(10140, Idle, false), (4, 1, Some(140)));
    assert_eq!(draw(10141, Idle, true), (0, 0, None));
    assert_eq!(draw(15141, Review, true), (0, 0, None));
    assert_eq!(draw(16141, Idle, false), (0, 0, Some(1680)));
    assert!(pet.hover(true));
    assert!(!pet.hover(true));
    let (wave, _) = pet.frame(Duration::from_secs(17), Idle, false).unwrap();
    assert_eq!(wave.rgba()[0], 3);
}

#[test]
fn settings_pick_pause_and_restore_static_without_changing_the_shared_journal() {
    use crate::{ui, Chime, Profile};
    use cpui::{Context, MotionEffect, Offscreen};
    let home = tempfile::tempdir().unwrap();
    pack(home.path(), "cat", b"unopened");
    pack(home.path(), "dog", b"unopened");
    let profile = Profile::local(home.path().join("data"));
    let desk = profile.open(0).unwrap();
    let mut app = Chime::new(desk, profile, None);
    app.sprites = Companion::new(Some(home.path().to_owned()));
    app.sprites.catalog = Some(discover_petdex_packs(&app.sprites.roots));
    let mut ctx = Context::new(ui::light().with_motion_effect(MotionEffect::Feedback, false));
    let mut surface = Offscreen::new(480., 1250., 1.).unwrap();
    let mut click = |app: &mut Chime, label: &str| {
        ctx.frame(&mut surface, app);
        let tree = ctx.accessibility();
        let bounds = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap_or_else(|| panic!("missing settings control {label}"))
            .1
            .bounds()
            .unwrap();
        ctx.input.pointer = Some((
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        ));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut surface, app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut surface, app);
    };
    click(&mut app, "设置");
    click(&mut app, "cat");
    assert_eq!(app.desk.data().preferences.pet_pack.as_deref(), Some("cat"));
    click(&mut app, "dog");
    click(&mut app, "暂停动画");
    let saved = app.profile.open(0).unwrap();
    assert_eq!(saved.data().preferences.pet_pack.as_deref(), Some("dog"));
    assert!(saved.data().preferences.pet_paused);
    assert_eq!(saved.data().journal.len(), 0);
    click(&mut app, "使用静态图");
    assert_eq!(
        app.profile.open(0).unwrap().data().preferences.pet_pack,
        None
    );
}

#[test]
fn companion_window_only_requests_timed_draws_for_playing_artwork() {
    use crate::{ui, Chime, Profile, PET_H, PET_W};
    use cpui::{App, Context, Offscreen, Ui};
    struct Overlay(Chime);
    impl App for Overlay {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.pet_ui(ui);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().to_owned());
    let desk = profile.open(0).unwrap();
    let mut app = Overlay(Chime::new(desk, profile, None));
    let mut ctx = Context::new(ui::light());
    let mut target = Offscreen::new_transparent(PET_W, PET_H, 1.).unwrap();
    assert!(ctx.frame(&mut target, &mut app).wake.is_none());
    app.0.sprites.sheet = Some(Sheet::decode(synthetic_sheet(9)).unwrap());
    let moving = ctx.frame(&mut target, &mut app);
    assert!(moving.wake.is_some());
    assert!(!moving.repaint);
    app.0
        .desk
        .save(0, |w, _| {
            w.preferences.pet_paused = true;
            Ok(())
        })
        .unwrap();
    let paused = ctx.frame(&mut target, &mut app);
    assert!(paused.wake.is_none());
    assert!(!paused.repaint);
}

#[test]
#[ignore = "manual check of the user's installed local WebP packs"]
fn installed_packs_decode_without_exporting_artwork() {
    let pet = Companion::new(crate::workspace::home());
    let packs = discover_petdex_packs(&pet.roots);
    assert!(!packs.is_empty(), "no local packs");
    for (index, pack) in packs.iter().enumerate() {
        let started = std::time::Instant::now();
        let sheet = Sheet::read(&pack.spritesheet_path).unwrap();
        let elapsed = started.elapsed();
        let unique = sheet
            .rows
            .iter()
            .flatten()
            .map(|image| image.rgba().as_ptr())
            .collect::<std::collections::HashSet<_>>()
            .len();
        eprintln!(
            "pack {}: read + decode + slice {elapsed:?}, {unique} unique bitmaps, {} bytes",
            index + 1,
            unique * 192 * 208 * 4
        );
    }
}
