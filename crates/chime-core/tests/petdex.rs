use chime_core::{discover_petdex_packs, PetAction};
use std::fs;

#[test]
fn standard_tracks_stop_before_padding_and_hold_the_last_pose() {
    use PetAction::*;
    let tracks = [
        (Idle, 6, 1920, 6600),
        (RunRight, 8, 220, 1060),
        (RunLeft, 8, 220, 1060),
        (Wave, 4, 280, 700),
        (Happy, 5, 280, 840),
        (AlertTodo, 8, 240, 1220),
        (Waiting, 6, 260, 1010),
        (AlertStock, 6, 220, 820),
        (Review, 6, 280, 1030),
    ];
    for (row, (action, count, hold, total)) in tracks.into_iter().enumerate() {
        assert_eq!(action.petdex_row(), row);
        let frames = action.frame_durations_ms();
        assert_eq!(frames.len(), count);
        assert_eq!(frames.last(), Some(&hold));
        assert_eq!(frames.iter().sum::<u64>(), total);
    }
}

#[test]
fn discovery_stays_inside_each_pack_and_deduplicates_local_roles() {
    let root = tempfile::tempdir().unwrap();
    let libraries = [root.path().join("first"), root.path().join("second")];
    for (dir, id, path) in [
        (libraries[0].join("one"), "Meow", "spritesheet.webp"),
        (libraries[1].join("two"), "meow", "spritesheet.webp"),
        (
            libraries[1].join("escape"),
            "outside",
            "../two/spritesheet.webp",
        ),
        (libraries[1].join("blank"), " ", "spritesheet.webp"),
    ] {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("spritesheet.webp"), b"not decoded by discovery").unwrap();
        fs::write(
            dir.join("pet.json"),
            serde_json::json!({"id":id,"spritesheetPath":path}).to_string(),
        )
        .unwrap();
    }
    #[cfg(unix)]
    {
        let dir = libraries[0].join("alias");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("pet.json"), r#"{"id":"escape"}"#).unwrap();
        std::os::unix::fs::symlink(
            libraries[0].join("one/spritesheet.webp"),
            dir.join("spritesheet.webp"),
        )
        .unwrap();
    }
    let found = discover_petdex_packs(&libraries);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "meow");
    assert_eq!(found[0].directory, libraries[0].join("one"));
}
