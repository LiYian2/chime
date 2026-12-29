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
fn price_input_preserves_the_market_and_never_reuses_a_deleted_hk_id() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let add = json!({"action":"price.add","actor":"reader",
        "params":{"id":"hk","code":"00386","target_price":4.645,"direction":"buy_below"}});
    let saved = call(add.clone());
    assert_eq!(saved["ok"], true, "{saved}");
    let get = call(json!({"action":"price.list","params":{"code":"00386"}}));
    assert_eq!(get["result"][0]["market_symbol"], "hk00386");
    assert_eq!(get["result"][0]["target_price"], 4.645);
    for code in ["0038", "80005", "00000", "0038X"] {
        let mut bad = add.clone();
        bad["params"]["id"] = json!(code);
        bad["params"]["code"] = json!(code);
        assert_eq!(call(bad)["ok"], false);
    }
    assert_eq!(
        call(json!({"action":"price.delete","actor":"reader","params":{"id":"hk"}}))["ok"],
        true
    );
    assert_eq!(call(json!({"action":"price.list"}))["result"], json!([]));
    let all = call(json!({"action":"price.list","params":{"include_deleted":true}}));
    assert_eq!(all["result"][0]["id"], "hk");
    assert_eq!(all["result"][0]["deleted"], true);
    assert_eq!(call(add)["ok"], false);
}

const AUTO_HK: &str = "auto-00f46db6-02cf-59ac-b3fd-9ee82dd67298";

fn automatic_hk() -> Value {
    json!({
        "id":AUTO_HK,"code":"00386","market_symbol":"hk00386",
        "analysis_source":"research:172f9cc6-7770-465a-bff2-4337793b51d1",
        "direction":"buy_below","target_price":4.645,
        "buffer_percent":0,"expires_at_ms":null
    })
}

fn ranking(version: &Value, rules: Value) -> Value {
    json!({"action":"price.reconcile","actor":"research-top10",
        "if_version":version,"deadline_ms":chrono::Utc::now().timestamp_millis()+60_000,
        "params":{"rules":rules}})
}

#[test]
fn automatic_watch_requires_the_host_actor_current_version_and_a_deadline() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let start = call(json!({"action":"price.list"}));
    let request = ranking(&start["version"], json!([automatic_hk()]));
    for (key, value) in [
        ("actor", json!("reader")),
        ("if_version", Value::Null),
        ("deadline_ms", Value::Null),
        ("request_id", json!("persistent-no-op")),
    ] {
        let mut invalid = request.clone();
        invalid[key] = value;
        assert_eq!(call(invalid)["error"]["code"], "invalid_request", "{key}");
    }
    let mut late = request.clone();
    late["deadline_ms"] = json!(1);
    assert_eq!(call(late)["error"]["code"], "deadline_elapsed");
    let user = call(
        json!({"action":"price.add","actor":"manual","params":{"id":"old","code":"510300","target_price":3.9,"direction":"buy_below"}}),
    );
    assert_eq!(call(request)["error"]["code"], "version_conflict");
    assert_eq!(
        call(json!({"action":"price.list"}))["version"],
        user["version"]
    );
}

#[test]
fn automatic_watch_validates_whole_selection_before_applying_it() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let start = call(json!({"action":"price.list"}));
    let bad = |rules: Value| {
        let result = call(ranking(&start["version"], rules.clone()));
        assert_eq!(result["ok"], false, "{rules}");
    };
    let base = automatic_hk();
    bad(json!([base, base]));
    let mut unique = Vec::new();
    for i in 1..=11 {
        let mut r = base.clone();
        r["id"] = json!(format!("auto-a1b2c3d4-1111-4111-8111-{i:012}"));
        r["code"] = json!(format!("{i:05}"));
        r["market_symbol"] = json!(format!("hk{i:05}"));
        unique.push(r);
    }
    bad(json!(unique));
    for change in [
        json!({"id":"manual"}),
        json!({"id":"auto-00112233445566778899aabbccddeeff"}),
        json!({"analysis_source":"someone"}),
        json!({"thesis":"secret"}),
        json!({"auto_selected":true}),
        json!({"last_price":5}),
        json!({"buffer_percent":1}),
        json!({"expires_at_ms":1}),
        json!({"target_price":4.6451}),
        json!({"direction":"invalid"}),
        json!({"market_symbol":"hk00001"}),
        json!({"code":"000000","market_symbol":"sz000000","target_price":2.0}),
        json!({"code":"500001","market_symbol":"sh500001","target_price":-1}),
    ] {
        let mut row = base.clone();
        row.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        bad(json!([unique[0], row]));
    }
    for key in base.as_object().unwrap().keys() {
        let mut row = base.clone();
        row.as_object_mut().unwrap().remove(key);
        bad(json!([row]));
    }
    let mut duplicate = base.clone();
    duplicate["id"] = unique[0]["id"].clone();
    bad(json!([base, duplicate]));
    assert_eq!(call(json!({"action":"price.list"})), start);
    unique.pop();
    let accepted = call(ranking(&start["version"], json!(unique)));
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(accepted["result"]["ids"].as_array().unwrap().len(), 10);
}

#[test]
fn automatic_watch_can_leave_an_empty_list_and_return_once_with_the_same_identity() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let start = call(json!({"action":"price.list"}));
    let add = call(ranking(&start["version"], json!([automatic_hk()])));
    let get = || call(json!({"action":"price.get","params":{"id":AUTO_HK}}))["result"].clone();
    let original = get();
    let empty = call(ranking(&add["version"], json!([])));
    assert_eq!(empty["result"], json!({"ids":[],"skipped":[]}));
    assert_eq!(empty["changed"], true, "{empty}");
    let dropped = get();
    assert_eq!(dropped["auto_selected"], false);
    assert_eq!(dropped["deleted"], false);
    assert_eq!(call(json!({"action":"price.list"}))["result"], json!([]));
    assert_eq!(
        call(json!({"action":"price.list","params":{"include_dormant":true}}))["result"],
        json!([dropped])
    );
    assert_eq!(
        call(ranking(&empty["version"], json!([])))["changed"],
        false
    );
    let mut revised = automatic_hk();
    revised["analysis_source"] = json!("research:dbf41393-e378-433f-85da-4ce997539dfd");
    revised["expires_at_ms"] = json!(4102444800000i64);
    revised["name"] = json!("新名称");
    let returned = call(ranking(&empty["version"], json!([revised])));
    assert_eq!(returned["result"], add["result"]);
    let active = get();
    assert_eq!(active["auto_selected"], true);
    assert_eq!(active["target_version"], original["target_version"]);
    assert_eq!(active["analysis_source"], revised["analysis_source"]);
    assert_eq!(active["expires_at_ms"], revised["expires_at_ms"]);
    assert_eq!(active["name"], "新名称");
    let audit = call(json!({"action":"audit.list"}));
    assert_eq!(audit["result"].as_array().unwrap().len(), 3);
    assert_eq!(
        audit["result"][1]["changes"][0]["after"]["auto_selected"],
        false
    );
    assert_eq!(
        call(ranking(&returned["version"], json!([revised])))["changed"],
        false
    );
}

#[test]
fn automatic_watch_preserves_manual_rules_including_paused_levels_and_similar_labels() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let mut manual = automatic_hk();
    manual["id"] = json!("human");
    manual["is_enabled"] = json!(false);
    manual["tags"] = json!(["auto", "top10"]);
    manual["thesis"] = json!("请保留");
    let saved = call(json!({"action":"price.add","params":manual,"actor":"research-top10"}));
    assert_eq!(saved["ok"], true);
    let original = call(json!({"action":"price.get","params":{"id":"human"}}))["result"].clone();
    assert!(original.get("auto_selected").is_none());
    let mut mainland = automatic_hk();
    mainland["id"] = json!("auto-9adfe001-b8f8-5823-95a0-9a041439870a");
    mainland["code"] = json!("510300");
    mainland["market_symbol"] = json!("sh510300");
    let add = call(ranking(
        &saved["version"],
        json!([automatic_hk(), mainland]),
    ));
    assert_eq!(
        add["result"],
        json!({"ids":[mainland["id"]],"skipped":[AUTO_HK]})
    );
    let now = call(json!({"action":"price.list"}));
    assert_eq!(now["result"].as_array().unwrap().len(), 2);
    assert_eq!(now["result"][0], original);
    let mut sell = automatic_hk();
    sell["direction"] = json!("sell_above");
    let changed = call(ranking(&add["version"], json!([sell])));
    assert_eq!(changed["result"], json!({"ids":[AUTO_HK],"skipped":[]}));
    assert_eq!(
        call(json!({"action":"price.get","params":{"id":"human"}}))["result"],
        original
    );
}

#[test]
fn automatic_watch_can_be_removed_permanently_but_not_forged_or_retargeted() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let start = call(json!({"action":"price.list"}));
    for action in ["price.add", "price.add_many"] {
        let mut fake = automatic_hk();
        fake["auto_selected"] = json!(true);
        let params = if action == "price.add" {
            fake
        } else {
            json!({"rules":[fake]})
        };
        assert_eq!(
            call(json!({"action":action,"actor":"manual","params":params}))["ok"],
            false
        );
    }
    let add = call(ranking(&start["version"], json!([automatic_hk()])));
    assert_eq!(add["ok"], true);
    let update = call(
        json!({"action":"price.update","actor":"person","params":{"id":AUTO_HK,"target_price":5}}),
    );
    assert_eq!(update["ok"], false, "{update}");
    let remove = call(json!({"action":"price.delete","actor":"person","params":{"id":AUTO_HK}}));
    assert_eq!(remove["changed"], true);
    let retry = call(ranking(&remove["version"], json!([automatic_hk()])));
    assert_eq!(retry["result"], json!({"ids":[],"skipped":[AUTO_HK]}));
    assert_eq!(retry["changed"], false);
    let tomb = call(json!({"action":"price.list","params":{"include_deleted":true}}));
    assert_eq!(tomb["result"][0]["deleted"], true);
    assert_eq!(tomb["result"][0]["auto_selected"], false);
}

#[test]
fn automatic_watch_enters_once_and_no_change_never_appends_an_audit() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let start = call(json!({"action":"price.list"}));
    let add = call(ranking(&start["version"], json!([automatic_hk()])));
    assert_eq!(add["ok"], true, "{add}");
    assert_eq!(add["result"], json!({"ids":[AUTO_HK],"skipped":[]}));
    assert_eq!(add["changed"], true);
    let item = call(json!({"action":"price.get","params":{"id":AUTO_HK}}));
    assert_eq!(item["result"]["auto_selected"], true);
    assert_eq!(item["result"]["target_price"], 4.645);
    assert_eq!(item["result"]["repeat_policy"], "daily_once");
    let same = call(ranking(&add["version"], json!([automatic_hk()])));
    assert_eq!(same["result"], add["result"]);
    assert_eq!(same["changed"], false);
    assert_eq!(same["version"], add["version"]);
    let audit = call(json!({"action":"audit.list"}));
    assert_eq!(audit["result"].as_array().unwrap().len(), 1);
    assert_eq!(audit["result"][0]["actor"], "research-top10");
    assert_eq!(audit["result"][0]["action"], "price.reconcile");
}

#[test]
fn a_reviewed_batch_of_levels_is_one_audited_addition_and_retries_are_read_only() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let prior = call(json!({"action":"price.add","actor":"existing",
        "params":{"id":"first","code":"510300","target_price":3.9,"direction":"buy_below"}}));
    assert_eq!(prior["ok"], true);
    let before = call(json!({"action":"price.get","params":{"id":"first"}}));
    let request = json!({"action":"price.add_many","actor":"research-device",
    "if_version":prior["version"],"request_id":"review-1","params":{"rules":[
        {"id":"mine-1","code":"510300","target_price":3.825,"direction":"buy_below","buffer_percent":0},
        {"id":"mine-2","code":"00386","target_price":4.645,"direction":"sell_above","buffer_percent":0}
    ]}});
    let mut expired = request.clone();
    expired["deadline_ms"] = json!(1);
    assert_eq!(call(expired.clone())["error"]["code"], "deadline_elapsed");
    assert_eq!(
        call(json!({"action":"price.get","params":{"id":"first"}})),
        before
    );
    let mut valid = request;
    valid["deadline_ms"] = json!(chrono::Utc::now().timestamp_millis() + 60_000);
    let added = call(valid);
    assert_eq!(added["ok"], true, "{added}");
    assert_eq!(added["result"], json!({"ids":["mine-1","mine-2"]}));
    // Replaying after expiry may read the existing receipt but cannot write again.
    let receipt = call(expired);
    assert_eq!(receipt["replayed"], true);
    assert_eq!(receipt["audit_id"], added["audit_id"]);
    let audit = call(json!({"action":"audit.get","params":{"id":receipt["audit_id"]}}));
    assert_eq!(audit["result"]["changes"].as_array().unwrap().len(), 2);
    assert_eq!(audit["result"]["actor"], "research-device");
    assert_eq!(
        call(json!({"action":"price.list"}))["result"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        call(json!({"action":"price.get","params":{"id":"first"}}))["result"],
        before["result"]
    );
}

#[test]
fn an_existing_or_repeated_level_rejects_the_entire_selection_without_side_effects() {
    let root = tempfile::tempdir().unwrap();
    let call = |request| run(root.path(), request);
    let existing = json!({"id":"old","code":"00386","target_price":4.645,"direction":"buy_below","is_enabled":false});
    let prior = call(json!({"action":"price.add","actor":"human","params":existing}));
    let candidate = json!({"id":"a","code":"00386","target_price":4.60,"direction":"buy_below"});
    let other = json!({"id":"b","code":"00386","target_price":4.645,"direction":"buy_below"});
    let original = call(json!({"action":"price.list"}));
    for override_fields in [
        json!({}),
        json!({"target_price":4.60}),
        json!({"id":"old","target_price":4.55}),
        json!({"id":"a","target_price":4.55}),
        json!({"code":"123"}),
        json!({"target_price":0}),
        json!({"last_price":100}),
    ] {
        let mut second = other.clone();
        second
            .as_object_mut()
            .unwrap()
            .extend(override_fields.as_object().unwrap().clone());
        let bad = call(json!({"action":"price.add_many","actor":"research-device",
            "if_version":prior["version"],"request_id":"attempt","params":{"rules":[candidate,second]}}));
        assert_eq!(bad["ok"], false, "{bad}");
        assert_eq!(call(json!({"action":"price.list"})), original);
    }
    assert_eq!(
        call(json!({"action":"audit.list"}))["result"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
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
