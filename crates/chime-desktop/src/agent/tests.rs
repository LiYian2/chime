use super::*;
use crate::workspace::Profile;
use std::fs;

fn request(action: &str, params: Value) -> Request {
    Request {
        action: action.into(),
        params,
        ..Default::default()
    }
}
fn add() -> Request {
    Request {
        actor: Some("notebook".into()),
        request_id: Some("reading-31".into()),
        ..request("todo.add", json!({"title":"读论文","notes":"附录"}))
    }
}
#[test]
fn audit_is_atomic_local_and_replicated_with_an_idempotent_receipt() {
    let temp = tempfile::tempdir().unwrap();
    let p = Profile::local(temp.path().join("left"));
    let mut d = p.open(0).unwrap();
    let created = execute(&mut d, add(), 100).unwrap();
    let id = created["result"]["id"].as_str().unwrap();
    let saved = fs::read(d.path()).unwrap();
    assert!(created["audit_id"].is_string());
    let mut d = p.open(0).unwrap();
    let again = execute(&mut d, add(), 200).unwrap();
    assert_eq!(again["result"], created["result"]);
    assert_eq!(again["replayed"], true);
    assert_eq!(again["audit_id"], created["audit_id"]);
    let mut different = add();
    different.params["title"] = json!("改了参数");
    assert_eq!(
        execute(&mut d, different, 300).unwrap_err().code,
        "request_conflict"
    );
    let read = execute(&mut d, request("todo.list", json!({})), 310).unwrap();
    assert_eq!(read["result"].as_array().unwrap().len(), 1);
    assert_eq!(fs::read(d.path()).unwrap(), saved);
    let mut remote = Profile::local(temp.path().join("right")).open(0).unwrap();
    remote
        .receive(&d.data().journal.since(&Default::default()).unwrap())
        .unwrap();
    assert_eq!(execute(&mut remote, add(), 400).unwrap()["replayed"], true);
    let info = execute(
        &mut remote,
        request("audit.list", json!({"record_id":id,"actor":"notebook"})),
        401,
    )
    .unwrap();
    let item = &info["result"][0];
    assert_eq!(item["source"], "cli");
    assert_eq!(item["device_id"], d.device_id());
    assert_eq!(item["request_id"], "reading-31");
    assert_eq!(item["at_ms"], 100);
    assert_eq!(item["changes"][0]["after"]["title"], "读论文");
    assert_eq!(item["id"], created["audit_id"]);
}

#[test]
fn updates_and_deletes_check_versions_and_leave_readable_history() {
    let temp = tempfile::tempdir().unwrap();
    let mut d = Profile::local(temp.path().into()).open(0).unwrap();
    let a = execute(&mut d, add(), 1).unwrap();
    let id = &a["result"]["id"];
    let edit = Request {
        actor: Some("assistant".into()),
        if_version: Some(a["version"].as_str().unwrap().into()),
        ..request("todo.update", json!({"id":id,"notes":"第 10 页"}))
    };
    let b = execute(&mut d, edit.clone(), 2).unwrap();
    assert!(b["changed"].as_bool().unwrap());
    assert_eq!(
        execute(&mut d, edit.clone(), 3).unwrap_err().code,
        "version_conflict"
    );
    let no_op = execute(
        &mut d,
        Request {
            if_version: None,
            ..edit
        },
        4,
    )
    .unwrap();
    assert_eq!(no_op["changed"], false);
    let delete = request("todo.delete", json!({"id":id}));
    assert!(execute(&mut d, delete.clone(), 4).is_err());
    let c = execute(
        &mut d,
        Request {
            actor: Some("assistant".into()),
            ..delete
        },
        5,
    )
    .unwrap();
    let trail = execute(&mut d, request("audit.list", json!({"record_id":id})), 6).unwrap();
    assert_eq!(trail["result"].as_array().unwrap().len(), 3);
    assert_eq!(
        trail["result"][1]["changes"][0]["before"],
        json!({"notes":"附录"})
    );
    let detail = execute(&mut d, request("audit.get", json!({"id":c["audit_id"]})), 7).unwrap();
    assert_eq!(
        detail["result"]["changes"][0]["before"]["notes"],
        "第 10 页"
    );
    assert_eq!(detail["result"]["changes"][0]["op"], "delete");
    let page = execute(
        &mut d,
        request("audit.list", json!({"before":c["audit_id"],"limit":1})),
        8,
    )
    .unwrap();
    assert_eq!(page["result"].as_array().unwrap().len(), 1);
    assert_eq!(page["result"][0]["id"], b["audit_id"]);
    assert!(d.data().tasks.get(id.as_str().unwrap()).is_none());
}

#[test]
fn failures_are_not_mutations_and_do_not_consume_a_key() {
    let temp = tempfile::tempdir().unwrap();
    let mut d = Profile::local(temp.path().to_owned()).open(0).unwrap();
    let before = fs::read(d.path()).unwrap();
    for bad in [
        Request {
            actor: Some(" ".into()),
            ..add()
        },
        Request {
            actor: Some("abc\ninvalid".into()),
            ..add()
        },
        Request {
            params: json!({"title":" "}),
            ..add()
        },
        Request {
            params: json!({"title":"test","updated_by":"other"}),
            ..add()
        },
        Request {
            params: json!(["test"]),
            ..add()
        },
        Request {
            action: "todo.unknown".into(),
            ..add()
        },
        Request {
            action: "audit.delete".into(),
            ..add()
        },
    ] {
        assert!(execute(&mut d, bad, 1).is_err());
    }
    assert_eq!(fs::read(d.path()).unwrap(), before);
    fs::rename(d.path(), temp.path().join("safe")).unwrap();
    fs::create_dir(d.path()).unwrap();
    assert!(execute(&mut d, add(), 1).is_err());
    assert_eq!(d.data().journal.len(), 0);
    assert!(d.data().tasks.todos.is_empty());
    fs::remove_dir(d.path()).unwrap();
    fs::rename(temp.path().join("safe"), d.path()).unwrap();
    assert!(execute(&mut d, add(), 2).unwrap()["audit_id"].is_string());
}

#[test]
fn describe_is_complete_and_contains_no_local_settings_or_user_data() {
    let catalog = catalog();
    let names = catalog
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["action"].as_str().unwrap())
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(names.len(), catalog.as_array().unwrap().len());
    for action in [
        "todo.add",
        "progress.list",
        "audit.list",
        "reminder.add",
        "price.delete",
        "hpc.get",
        "step.delete",
    ] {
        assert!(names.contains(action));
    }
}

#[test]
fn an_identical_patch_cannot_overwrite_a_newer_edit_on_retry() {
    let temp = tempfile::tempdir().unwrap();
    let mut d = Profile::local(temp.path().to_owned()).open(0).unwrap();
    let id = execute(&mut d, add(), 1).unwrap()["result"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let edit = Request {
        actor: Some("notes".into()),
        request_id: Some("patch-1".into()),
        ..request("todo.update", json!({"id":id,"title":"读论文"}))
    };
    let noop = execute(&mut d, edit.clone(), 2).unwrap();
    assert_eq!(noop["changed"], false);
    assert!(noop["audit_id"].is_null());
    d.save(3, |w, s| Ok(w.tasks.edit(&id, "新标题", "", None, s)?))
        .unwrap();
    let retry = execute(&mut d, edit.clone(), 4).unwrap();
    assert_eq!(retry["replayed"], true);
    assert_eq!(d.data().tasks.get(&id).unwrap().title, "新标题");
    let mut b = Profile::local(temp.path().join("other")).open(0).unwrap();
    b.receive(&d.data().journal.since(&Default::default()).unwrap())
        .unwrap();
    assert_eq!(execute(&mut b, edit, 5).unwrap()["replayed"], true);
    assert_eq!(b.data().history().len(), 2);
}

#[test]
fn two_offline_writers_using_the_same_key_require_review_after_reconnect() {
    let root = tempfile::tempdir().unwrap();
    let mut a = Profile::local(root.path().join("a")).open(0).unwrap();
    let mut b = Profile::local(root.path().join("b")).open(0).unwrap();
    execute(&mut a, add(), 1).unwrap();
    execute(&mut b, add(), 1).unwrap();
    a.receive(&b.data().journal.since(&Default::default()).unwrap())
        .unwrap();
    assert_eq!(
        execute(&mut a, add(), 4).unwrap_err().code,
        "request_conflict"
    );
    let records = execute(
        &mut a,
        request("audit.list", json!({"request_id":"reading-31"})),
        5,
    )
    .unwrap();
    assert_eq!(records["result"].as_array().unwrap().len(), 2);
}
