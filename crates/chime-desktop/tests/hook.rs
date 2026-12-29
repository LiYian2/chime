//! The hook process must never launch the UI, write a workspace or respond to Codex.
#![cfg(unix)]
use std::{
    io::Write,
    os::unix::{fs::PermissionsExt, net::UnixDatagram},
    process::{Command, Stdio},
    time::Duration,
};
#[test]
fn hook_is_silent_and_only_forwards_metadata_when_chime_is_listening() {
    let dir = tempfile::tempdir().unwrap();
    // On macOS the default TMPDIR may start with /var, a symlink.
    let profile = dir.path().canonicalize().unwrap().join("db");
    let build = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_chime-desktop"));
        cmd.env_clear()
            .env("HOME", dir.path())
            .arg("--data-dir")
            .arg(&profile);
        cmd
    };
    let help = build().arg("--help").output().unwrap();
    assert!(String::from_utf8_lossy(&help.stdout).contains("--codex-hook"));
    let run = |input: &str| {
        let mut child = build()
            .arg("--codex-hook")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let r = child.wait_with_output().unwrap();
        assert!(r.status.success() && r.stdout.is_empty() && r.stderr.is_empty());
    };
    let secret = r#"{"hook_event_name":"PermissionRequest","session_id":"28528f57-307a-40fd-8712-a1772b4f3daa","turn_id":"opaque","tool_input":{"command":"sensitive"},"prompt":"private"}"#;
    run(secret);
    assert!(!profile.exists());
    std::fs::create_dir(&profile).unwrap();
    std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = profile.join(".codex-hook.sock");
    let chan = UnixDatagram::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    chan.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    run(secret);
    let mut data = [0; 256];
    let n = chan.recv(&mut data).unwrap();
    assert_eq!(n, 19);
    assert!(!data.windows(9).any(|w| w == b"sensitive"));
    run(r#"{"session_id":"private","hook_event_name":"bad"}"#);
    chan.set_nonblocking(true).unwrap();
    assert!(chan.recv(&mut data).is_err());
    assert_eq!(profile.read_dir().unwrap().count(), 1);
}
