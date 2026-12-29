//! Exercise the foreground service without opening a desktop or using a live feed.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use serde_json::{json, Value};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn command(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_chime-desktop"));
    cmd.env_clear()
        .env("HOME", home)
        .arg("--data-dir")
        .arg(home.join("profile"));
    cmd
}

fn query(home: &Path, action: &str, params: Value) -> Value {
    let output = command(home)
        .args([
            "cli",
            action,
            &params.to_string(),
            "--actor",
            "trial",
            "--defer-sync",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.terminate();
        }
    }
}
impl Service {
    fn terminate(&mut self) -> Option<std::process::ExitStatus> {
        use rustix::process::{kill_process, Pid, Signal};
        let _ = kill_process(Pid::from_child(&self.0), Signal::TERM);
        let end = Instant::now() + Duration::from_secs(6);
        while Instant::now() < end {
            if let Ok(Some(status)) = self.0.try_wait() {
                return Some(status);
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
        None
    }
    fn stop(mut self) {
        assert!(
            self.terminate().is_some_and(|status| status.success()),
            "service failed graceful shutdown"
        );
    }
    fn start(home: &Path) -> Self {
        let mut service = Self(
            command(home)
                .arg("--monitor")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        service.wait_ready(home);
        service
    }
    fn wait_ready(&mut self, home: &Path) -> Value {
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            assert!(self.0.try_wait().unwrap().is_none(), "service exited");
            let status = query(home, "price.list", json!({}));
            if status["monitor"]["owner"] == "headless" {
                return status;
            }
            assert!(Instant::now() < end, "monitor not ready: {status}");
            thread::sleep(Duration::from_millis(60));
        }
    }
}

#[test]
fn second_monitor_cannot_take_over_during_a_foreground_session() {
    use rustix::fs::{mkfifoat, Mode, CWD};
    use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt};
    let data = tempfile::tempdir().unwrap();
    let home = data.path();
    let mut service = Service::start(home);
    // The import command takes the same foreground lease as the GUI. Keep
    // its input open to hold that session without opening a graphical window.
    let input = home.join("import");
    mkfifoat(CWD, &input, Mode::RUSR | Mode::WUSR).unwrap();
    let mut foreground = Service(
        command(home)
            .arg("--import-rules")
            .arg(&input)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let end = Instant::now() + Duration::from_secs(6);
    let pipe = loop {
        match OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&input)
        {
            Ok(out) => break out,
            Err(e) if e.raw_os_error() == Some(libc::ENXIO) && Instant::now() < end => {
                assert!(foreground.0.try_wait().unwrap().is_none());
                thread::sleep(Duration::from_millis(40));
            }
            Err(e) => panic!("foreground never acquired the profile: {e}"),
        }
    };
    let mut second = Service(
        command(home)
            .arg("--monitor")
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let end = Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(status) = second.0.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        assert!(
            Instant::now() < end,
            "a second service was allowed to wait for the same profile"
        );
        thread::sleep(Duration::from_millis(40));
    }
    assert!(!command(home)
        .arg("--sync-off")
        .output()
        .unwrap()
        .status
        .success());
    drop(pipe);
    assert!(!foreground.0.wait().unwrap().success()); // empty input
    assert_eq!(service.wait_ready(home)["result"], json!([]));
    service.stop();
}

#[test]
fn service_yields_to_foreground_changes_and_reloads_sync_without_the_alias() {
    let data = tempfile::tempdir().unwrap();
    let home = data.path();
    let mut service = Service::start(home);
    let room = "sensitive-test-group";
    // A local host exchange uses the application protocol without any SSH or network.
    let out = command(home).args(["--sync-host", room]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        let info = service.wait_ready(home);
        assert!(!info.to_string().contains(room));
        let sync = &info["monitor"]["sync"];
        if sync["state"] == "active" {
            assert_eq!(info["sync"]["state"], "background");
            assert!(sync["checked_at_ms"].is_i64());
            assert_eq!(sync["online"], false);
            assert_eq!(sync["confirmed"], false);
            break;
        }
        assert!(Instant::now() < end, "sync never active: {info}");
        thread::sleep(Duration::from_millis(60));
    }
    let out = command(home).arg("--sync-off").output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let info = service.wait_ready(home);
    assert_eq!(info["monitor"]["sync"]["state"], "paused");
    assert_eq!(info["monitor"]["sync"]["checked_at_ms"], Value::Null);
    service.stop();
}

#[test]
fn unattended_writer_serves_the_cli_and_recovers_after_restart() {
    let data = tempfile::tempdir().unwrap();
    let home = data.path();
    let service = Service::start(home);
    let saved = query(
        home,
        "price.add",
        json!({
            "id":"existing","code":"00700","target_price":350,
            "direction":"buy_below","is_enabled":false
        }),
    );
    assert_eq!(saved["changed"], true);
    let before = query(home, "price.list", json!({}));
    assert_eq!(before["monitor"]["state"], "idle");
    assert_eq!(before["monitor"]["owner"], "headless");
    assert_eq!(before["monitor"]["sync"]["state"], "off");
    assert_eq!(before["result"][0]["is_enabled"], false);
    service.stop();
    let restarted = Service::start(home);
    let after = query(home, "price.list", json!({}));
    assert_eq!(after["version"], before["version"]);
    assert_eq!(after["result"], before["result"]);
    assert_eq!(
        query(home, "audit.list", json!({}))["result"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    restarted.stop();
}

#[test]
fn service_is_explicit_and_invalid_commands_do_not_open_the_profile() {
    let root = tempfile::tempdir().unwrap();
    let help = command(root.path()).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--monitor"));
    for args in [
        ["--monitor", "--tray"],
        ["--demo", "--monitor"],
        ["--monitor", "--sync-off"],
    ] {
        let out = command(root.path()).args(args).output().unwrap();
        assert!(!out.status.success());
    }
    assert!(!root.path().join("profile").exists());
}
