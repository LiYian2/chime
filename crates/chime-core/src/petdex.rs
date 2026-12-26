use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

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
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let manifest: PetdexManifest = serde_json::from_str(&raw).ok()?;
    let sheet_rel = manifest
        .spritesheet_path
        .unwrap_or_else(|| "spritesheet.webp".into());
    let spritesheet_path = dir.join(sheet_rel);
    if !spritesheet_path.exists() {
        return None;
    }

    let folder_name = dir.file_name()?.to_string_lossy().to_string();
    let id = manifest
        .id
        .unwrap_or_else(|| folder_name.clone())
        .to_lowercase();
    let display_name = manifest.display_name.unwrap_or(folder_name);

    Some(PetPack {
        id,
        display_name,
        directory: dir.to_path_buf(),
        spritesheet_path,
    })
}
