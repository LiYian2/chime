//! A scanner can decide whether to fetch prices without creating a workspace.
use serde_json::Value;
use std::process::Command;

#[test]
fn trading_sessions_are_read_only_and_omit_any_personal_state() {
    let tmp = tempfile::tempdir().unwrap();
    for (params, valid) in [("{}", true), (r#"{"allow_closed":true}"#, false)] {
        let out = Command::new(env!("CARGO_BIN_EXE_chime-desktop"))
            .arg("--data-dir")
            .arg(tmp.path())
            .args(["cli", "price.sessions", params, "--defer-sync"])
            .env_remove("CHIME_ACTOR")
            .env_remove("CHIME_SYNC_PATH")
            .output()
            .unwrap();
        assert_eq!(out.status.success(), valid, "{out:?}");
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["ok"], valid);
        if valid {
            assert_eq!(reply["changed"], false);
            assert!(reply["version"].is_null());
            let data = &reply["result"];
            let now = data["checked_at_ms"].as_i64().unwrap();
            assert_eq!(data["markets"].as_object().unwrap().len(), 4);
            for market in ["XSHG", "XSHE", "XBSE", "XHKG"] {
                let session = &data["markets"][market];
                assert!(session["open"].is_boolean());
                assert!(session["continuous"].is_boolean());
                if session["continuous"] == true {
                    assert_eq!(session["open"], true);
                }
                assert!(session["status"].is_string());
                if let Some(next) = session["next_open_ms"].as_i64() {
                    assert!(next > now);
                }
            }
            assert_eq!(data["markets"]["XSHG"], data["markets"]["XBSE"]);
        }
    }
    assert!(tmp.path().read_dir().unwrap().next().is_none());
}
