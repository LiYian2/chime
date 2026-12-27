use chime_core::local::LocalStore;

#[test]
fn independent_installations_keep_their_identity_and_edits_without_sync() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mac/workspace.json");
    let mut mac = LocalStore::<Vec<String>>::open(&file, None).unwrap();
    assert!(mac.data().is_empty());
    let id = mac.device_id().to_owned();
    mac.edit(|items| {
        items.push("论文读到第 12 页".to_owned());
        Ok(())
    })
    .unwrap();
    drop(mac);
    let reopened = LocalStore::<Vec<String>>::open(&file, None).unwrap();
    let other =
        LocalStore::<Vec<String>>::open(dir.path().join("linux/workspace.json"), None).unwrap();
    assert_eq!(reopened.data(), &["论文读到第 12 页"]);
    assert_eq!(reopened.device_id(), id);
    assert!(!id.is_empty());
    assert_ne!(other.device_id(), id);
}

#[test]
fn unreadable_or_future_profiles_are_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    for raw in [
        "{",
        r#"{"local_format":2,"device_id":"mac","data":[]}"#,
        r#"{"local_format":1,"device_id":"  ","data":[]}"#,
        r#"{"local_format":1,"device_id":"mac","data":[],"new_data":42}"#,
    ] {
        std::fs::write(&path, raw).unwrap();
        assert!(
            LocalStore::<Vec<String>>::open(&path, None).is_err(),
            "{raw}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
    }
}

#[test]
fn invalid_or_failed_writes_leave_the_last_saved_state_usable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    let mut store = LocalStore::<Vec<String>>::open(&path, Some("test-mac")).unwrap();
    let failed: Result<(), _> = store.edit(|data| {
        data.push("unsaved".into());
        Err("invalid".into())
    });
    assert!(failed.is_err());
    assert!(store.data().is_empty());

    let existing = dir.path().join("backup.json");
    std::fs::rename(&path, &existing).unwrap();
    std::fs::create_dir(&path).unwrap();
    let failed = store.edit(|data| {
        data.push("unsaved".into());
        Ok(())
    });
    assert!(failed.is_err());
    assert!(store.data().is_empty());
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&existing, &path).unwrap();
    assert!(LocalStore::<Vec<String>>::open(&path, None)
        .unwrap()
        .data()
        .is_empty());
}

#[test]
fn file_exchange_rejects_unknown_versions_instead_of_discarding_new_data() {
    use chime_core::{LocalFileSyncTransport, SyncTransport};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.json");
    std::fs::write(
        &path,
        r#"{"schema_version":2,"device_id":"test","exported_at_ms":12,"later_data":[1,2]}"#,
    )
    .unwrap();
    assert!(LocalFileSyncTransport::new(&path).pull().is_err());
}

#[test]
fn a_stale_writer_cannot_replace_a_newer_or_damaged_profile() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("workspace.json");
    let mut editor = LocalStore::<Vec<u8>>::open(&file, None).unwrap();
    editor
        .edit(|v| {
            v.push(1);
            Ok(())
        })
        .unwrap();
    let mut stale = LocalStore::<Vec<u8>>::open(&file, None).unwrap();
    editor
        .edit(|v| {
            v[0] = 2;
            Ok(())
        })
        .unwrap();
    assert!(stale
        .edit(|v| {
            v[0] = 3;
            Ok(())
        })
        .is_err());
    assert_eq!(stale.data(), &[1]);
    assert_eq!(
        LocalStore::<Vec<u8>>::open(&file, None).unwrap().data(),
        &[2]
    );
    std::fs::write(&file, "{").unwrap();
    assert!(editor
        .edit(|v| {
            v.clear();
            Ok(())
        })
        .is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{");
}
