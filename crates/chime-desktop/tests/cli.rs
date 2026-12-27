//! Exercise the real executable with no display, SSH configuration or real data.
use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn run(dir: &Path, req: Value) -> Value {
    let mut p = Command::new(env!("CARGO_BIN_EXE_chime-desktop"))
        .arg("--data-dir")
        .arg(dir)
        .args(["cli", "-", "--defer-sync"])
        .env_remove("CHIME_ACTOR")
        .env_remove("CHIME_DEVICE_ID")
        .env_remove("CHIME_SYNC_PATH")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin
        .take()
        .unwrap()
        .write_all(req.to_string().as_bytes())
        .unwrap();
    let out = p.wait_with_output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{out:?}"));
    assert_eq!(v["ok"], out.status.success());
    assert!(out.stderr.is_empty(), "{out:?}");
    v
}
#[test]
fn private_input_supports_a_full_lifecycle_without_the_desktop() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("资料 and notes");
    let call = |request| run(&dir, request);
    assert_eq!(
        call(json!({"action":"todo.add","params":{"title":"bad"}}))["ok"],
        false
    );
    assert!(!dir.exists());
    let new = json!({"action":"todo.add","params":{"title":"读论文"},"actor":"reader","request_id":"t-1"});
    let first = call(new.clone());
    assert_eq!(first["changed"], true);
    assert_eq!(call(new)["replayed"], true);
    let t = &first["result"]["id"];
    let step =
        call(json!({"action":"step.add","params":{"todo_id":t,"title":"方法"},"actor":"reader"}));
    let s = &step["result"]["id"];
    assert_eq!(
        call(
            json!({"action":"step.update","params":{"todo_id":t,"id":s,"is_done":true},"actor":"reader"})
        )["ok"],
        true
    );
    let question = call(
        json!({"action":"progress.add","params":{"todo_id":t,"step_id":s,"position":"12","question":"式 4？"},"actor":"reader"}),
    );
    let detail = call(json!({"action":"todo.get","params":{"id":t}}));
    assert_eq!(detail["result"]["resume"]["position"], "12");
    assert_eq!(
        detail["result"]["open_questions"][0]["id"],
        question["result"]["id"]
    );
    let stale = call(
        json!({"action":"todo.delete","params":{"id":t},"actor":"reader","if_version":first["version"]}),
    );
    assert_eq!(stale["error"]["code"], "version_conflict");
    let del = call(
        json!({"action":"todo.delete","params":{"id":t},"actor":"reader","if_version":detail["version"]}),
    );
    assert_eq!(call(json!({"action":"todo.list"}))["result"], json!([]));
    let audit = call(json!({"action":"audit.get","params":{"id":del["audit_id"]}}));
    assert_eq!(audit["result"]["changes"][0]["before"]["title"], "读论文");
    assert_eq!(audit["result"]["actor"], "reader");
    assert_eq!(
        call(json!({"action":"audit.list","params":{"record_id":t}}))["result"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert!(!audit.to_string().contains("workspace.json"));
}

#[test]
fn concurrent_processes_serialize_writes_and_retry_one_request_only_once() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut ids = std::thread::scope(|scope| {
        let jobs:Vec<_>=(0..12).map(|n|scope.spawn(move||{
            let key=if n<6 {0} else {n};
            run(dir,json!({"action":"todo.add","actor":"tester","request_id":format!("req-{key}"),"params":{"title":format!("测试 {key}")}}))
        })).collect();
        jobs.into_iter()
            .map(|job| {
                let r = job.join().unwrap();
                assert_eq!(r["ok"], true, "{r}");
                r["result"]["id"].as_str().unwrap().to_string()
            })
            .collect::<Vec<_>>()
    });
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 7);
    for op in ["todo.list", "audit.list"] {
        assert_eq!(
            run(dir, json!({"action":op}))["result"]
                .as_array()
                .unwrap()
                .len(),
            7
        );
    }
}

#[test]
fn packaged_version_is_available_without_a_display_or_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_chime-desktop"))
        .arg("--version")
        .env("CHIME_DATA_DIR", temp.path())
        .env_remove("CHIME_SYNC_PATH")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        concat!("Chime ", env!("CARGO_PKG_VERSION"))
    );
    assert!(temp.path().read_dir().unwrap().next().is_none());
}
