use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PetAction {
    Idle,
    RunRight,
    RunLeft,
    Wave,
    Happy,
    AlertTodo,
    Waiting,
    AlertStock,
    Review,
}

impl PetAction {
    pub const ROWS: [Self; 9] = [
        Self::Idle,
        Self::RunRight,
        Self::RunLeft,
        Self::Wave,
        Self::Happy,
        Self::AlertTodo,
        Self::Waiting,
        Self::AlertStock,
        Self::Review,
    ];

    /// Standard Petdex / Codex v1/v2 spritesheet row index (8 cols × 9 or 11 rows, 192×208/cell).
    pub fn petdex_row(self) -> usize {
        match self {
            PetAction::Idle => 0,
            PetAction::RunRight => 1,
            PetAction::RunLeft => 2,
            PetAction::Wave => 3,
            PetAction::Happy => 4,
            PetAction::AlertTodo => 5,
            PetAction::Waiting => 6,
            PetAction::AlertStock => 7,
            PetAction::Review => 8,
        }
    }

    /// Only the populated cells in each Codex animation row. The slow idle
    /// cadence keeps the desktop companion still between small movements.
    pub fn frame_durations_ms(self) -> &'static [u64] {
        match self {
            Self::Idle => &[1680, 660, 660, 840, 840, 1920],
            Self::RunRight | Self::RunLeft => &[120, 120, 120, 120, 120, 120, 120, 220],
            Self::Wave => &[140, 140, 140, 280],
            Self::Happy => &[140, 140, 140, 140, 280],
            Self::AlertTodo => &[140, 140, 140, 140, 140, 140, 140, 240],
            Self::Waiting => &[150, 150, 150, 150, 150, 260],
            Self::AlertStock => &[120, 120, 120, 120, 120, 220],
            Self::Review => &[150, 150, 150, 150, 150, 280],
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct PetdexManifest {
    pub id: Option<String>,
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
    pub description: Option<String>,
    #[serde(rename = "spritesheetPath")]
    pub spritesheet_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetPack {
    pub id: String,
    pub display_name: String,
    pub directory: PathBuf,
    pub spritesheet_path: PathBuf,
}

pub fn discover_petdex_packs(roots: &[PathBuf]) -> Vec<PetPack> {
    let mut packs = Vec::new();
    let mut seen = BTreeSet::new();

    for root in roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();

        for dir in dirs {
            if let Some(pack) = load_pack_dir(&dir) {
                if seen.insert(pack.id.clone()) {
                    packs.push(pack);
                }
            }
        }
    }
    packs
}

fn load_pack_dir(dir: &Path) -> Option<PetPack> {
    let manifest_path = dir.join("pet.json");
    const LIMIT: u64 = 64 * 1024;
    let meta = manifest_path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut raw = Vec::new();
    fs::File::open(&manifest_path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() as u64 > LIMIT {
        return None;
    }
    let manifest: PetdexManifest = serde_json::from_slice(&raw).ok()?;
    let sheet_rel = manifest
        .spritesheet_path
        .unwrap_or_else(|| "spritesheet.webp".into());
    // A manifest may use a subdirectory, but must never select files outside
    // its own package (including through symlinks).
    let mut spritesheet_path = dir.to_owned();
    for component in Path::new(&sheet_rel).components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(name) => spritesheet_path.push(name),
            _ => return None,
        }
        if spritesheet_path.symlink_metadata().ok()?.is_symlink() {
            return None;
        }
    }
    if !spritesheet_path.is_file() {
        return None;
    }

    let folder_name = dir.file_name()?.to_string_lossy().to_string();
    let id = manifest
        .id
        .unwrap_or_else(|| folder_name.clone())
        .to_lowercase();
    let display_name = manifest.display_name.unwrap_or(folder_name);
    if [&id, &display_name]
        .iter()
        .any(|s| s.trim().is_empty() || s.len() > 256 || s.chars().any(char::is_control))
    {
        return None;
    }

    Some(PetPack {
        id,
        display_name,
        directory: dir.to_path_buf(),
        spritesheet_path,
    })
}
