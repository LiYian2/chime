use super::*;
use crate::{
    agent::{execute, prices, Request},
    market::Delivery,
    workspace::{Desk, Profile},
};
use chime_core::local::write_json;
use cpui::Waker;
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    time::Duration,
};

#[test]
fn no_configuration_or_a_demo_keeps_delivery_off() {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().into());
    assert_eq!(Push::load(&profile).status(), "未启用");
    let demo = Profile::demo().unwrap();
    std::fs::write(demo.dir.join("push.json"), b"bad config").unwrap();
    assert_eq!(Push::load(&demo).status(), "未启用");
}

const TOPIC: &str = "topic-for-ntfy-offline-tests-only";
const TOKEN: &str = "tk_only_used_for_fake_transport";
const KEY: &str = "00000000000000000000000000001234";
fn config() -> serde_json::Value {
    json!({"enabled":true, "topic":TOPIC,"token":TOKEN,"sequence_key":KEY})
}

#[test]
fn only_an_explicit_local_private_configuration_enables_push() {
    let dir = tempfile::tempdir().unwrap();
    let p = Profile::local(dir.path().into());
    fs::set_permissions(&p.dir, fs::Permissions::from_mode(0o700)).unwrap();
    let f = p.dir.join("push.json");
    let invalid = |status: &str| {
        assert_ne!(status, "已启用");
        for value in [TOPIC, TOKEN, KEY] {
            assert!(!status.contains(value));
        }
    };
    for (field, value) in [
        ("topic", json!("bad\nurl = https://example.invalid")),
        ("topic", json!("test")),
        ("topic", json!(KEY)),
        ("token", json!("tk_bad\"\nlocation")),
        ("token", json!(KEY)),
        ("sequence_key", json!("bad")),
        ("url", json!("https://example.invalid")),
    ] {
        let mut cfg = config();
        cfg[field] = value;
        write_json(&f, &cfg).unwrap();
        invalid(Push::load(&p).status());
    }
    write_json(&f, &json!([true, TOPIC, TOKEN, KEY])).unwrap();
    invalid(Push::load(&p).status());
    let mut cfg = config();
    cfg["enabled"] = json!(false);
    write_json(&f, &cfg).unwrap();
    assert_eq!(Push::load(&p).status(), "未启用");
    write_json(&f, &config()).unwrap();
    assert_eq!(Push::load(&p).status(), "已启用");
    fs::set_permissions(&p.dir, fs::Permissions::from_mode(0o770)).unwrap();
    invalid(Push::load(&p).status());
    fs::set_permissions(&p.dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
    invalid(Push::load(&p).status());
    fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
    let other = p.dir.join("other");
    fs::hard_link(&f, &other).unwrap();
    invalid(Push::load(&p).status());
    fs::remove_file(&f).unwrap();
    symlink(&other, &f).unwrap();
    invalid(Push::load(&p).status());
}

const NOW: i64 = 1_800_000_000_000;
const LIMIT: Duration = Duration::from_secs(3);

/// Stand in for curl's standard input and output. No live provider or
/// desktop credentials, including when a test assertion fails.
struct Phone {
    push: Push,
    request: Receiver<String>,
    response: Sender<Result<(u16, Vec<u8>), ()>>,
    wake: Waker,
    completed: Receiver<()>,
}
impl Phone {
    fn start(p: &Profile) -> Self {
        let (rx, request) = mpsc::channel();
        let (response, answers) = mpsc::channel();
        let answers = Mutex::new(answers);
        let (tx, completed) = mpsc::channel();
        let push = Push::with_transport(
            p,
            Arc::new(move |stdin| {
                rx.send(String::from(stdin)).unwrap();
                answers.lock().unwrap().recv_timeout(LIMIT).unwrap()
            }),
        );
        let wake = Waker::new(move || {
            let _ = tx.send(());
        });
        Self {
            push,
            request,
            response,
            wake,
            completed,
        }
    }
    fn tick(&mut self, d: &Desk, now: i64) -> Option<i64> {
        self.push.tick(d.data(), now, self.wake.clone())
    }
    fn request(&self) -> String {
        self.request
            .recv_timeout(LIMIT)
            .expect("expected a push request")
    }
    fn finish(&self, response: Result<(u16, Vec<u8>), ()>) {
        self.response.send(response).unwrap();
        self.completed
            .recv_timeout(LIMIT)
            .expect("push worker wakes CPUI");
    }
    fn accepted(&self, sequence: &str, event: &str) {
        let body = json!({"event":event,"topic":TOPIC,"sequence_id":sequence});
        self.finish(Ok((200, body.to_string().into_bytes())));
    }
}

fn device(path: &std::path::Path) -> (Profile, Desk) {
    let p = Profile::local(path.into());
    let d = p.open(NOW - 5000).unwrap();
    fs::set_permissions(&p.dir, fs::Permissions::from_mode(0o700)).unwrap();
    write_json(&p.dir.join("push.json"), &config()).unwrap();
    (p, d)
}

fn sequence(request: &str) -> &str {
    let path = request
        .lines()
        .find_map(|line| line.strip_prefix("url = \"https://ntfy.sh/"))
        .unwrap();
    let (topic, rest) = path.trim_end_matches('"').split_once('/').unwrap();
    assert_eq!(topic, TOPIC);
    let id = rest.split('/').next().unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    id
}

// Test the real publisher and receipt parser without contacting a public topic.
// A private Unix socket is the only route available to this test transport.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires CHIME_NTFY_TEST_BIN pointing to an official ntfy server binary"]
fn official_ntfy_accepts_minimal_updates_and_acknowledgment() {
    use std::{
        io::Write,
        os::unix::fs::FileTypeExt,
        process::{Child, Command, Stdio},
    };
    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let exe = PathBuf::from(std::env::var_os("CHIME_NTFY_TEST_BIN").unwrap());
    assert!(exe.is_absolute() && exe.is_file());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(root.join("server.yml"), "{}\n").unwrap();
    let socket = root.join("ntfy.sock");
    let mut server = Server(
        Command::new(exe)
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("TMPDIR", root)
            .args([
                "serve",
                "--config",
                "server.yml",
                "--listen-http=-",
                "--listen-unix",
                "ntfy.sock",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        assert!(server.0.try_wait().unwrap().is_none(), "ntfy exited");
        if socket.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(socket.symlink_metadata().unwrap().file_type().is_socket());
    let mut values = config();
    values.as_object_mut().unwrap().remove("token");
    let cfg: Config = serde_json::from_value(values).unwrap();
    let seq = cfg.key("test", "anonymous");
    for (packet, expected) in [
        (Packet::Prices(1), Some("1 档价位待确认")),
        (Packet::Prices(2), Some("2 档价位待确认")),
        (Packet::Clear, None),
    ] {
        let socket = socket.clone();
        let transport: Transport = Arc::new(move |input| {
            let local = input.replace("https://ntfy.sh/", "http://localhost/");
            assert!(!local.contains("https:") && !local.contains("Authorization"));
            let mut child = Command::new("/usr/bin/curl")
                .env_clear()
                .args(["-q", "-fsS", "--max-time", "5", "--unix-socket"])
                .arg(&socket)
                .args([
                    "--proto",
                    "=http",
                    "--write-out",
                    "%{http_code}",
                    "--config",
                    "-",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(local.as_bytes())
                .unwrap();
            let reply = child.wait_with_output().unwrap();
            assert!(reply.status.success());
            let bytes = reply.stdout.strip_suffix(b"200").unwrap();
            let body: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            if let Some(text) = expected {
                assert_eq!(body["message"], text);
                assert_eq!(body["priority"], 4);
                assert_eq!(body["title"], "Chime");
            }
            Ok((200, bytes.to_vec()))
        });
        assert!(cfg.send(&transport, &seq, packet).is_ok());
    }
}

#[test]
fn only_the_firing_device_posts_one_minimal_summary_for_the_batch() {
    let dir = tempfile::tempdir().unwrap();
    let (a, mut left) = device(&dir.path().join("a"));
    let (b, mut right) = device(&dir.path().join("b"));
    let mut sender = Phone::start(&a);
    let mut peer = Phone::start(&b);
    for title in ["私有实验名称", "token in the title!"] {
        left.add_once(title, None, NOW - 1000, NOW - 2000).unwrap();
    }
    let fired = left.poll(NOW).unwrap();
    let batch = left.data().journal.since(&Default::default()).unwrap();
    right.receive(&batch).unwrap();
    sender.push.reminders(&fired, NOW);
    peer.push.reminders(&right.poll(NOW).unwrap(), NOW);
    sender.tick(&left, NOW);
    // The worker is blocked until we reply. The desktop stays responsive.
    let request = sender.request();
    let id = sequence(&request);
    let expected = format!(
        "url = \"https://ntfy.sh/{TOPIC}/{id}\"\n\
         request = \"POST\"\n\
         header = \"Authorization: Bearer {TOKEN}\"\n\
         header = \"Title: Chime\"\n\
         header = \"Priority: 4\"\n\
         data-binary = \"2 条提醒待确认\"\n"
    );
    assert_eq!(request, expected);
    for value in [
        KEY,
        &fired[0].id,
        &fired[0].reminder_id,
        left.device_id(),
        "私有实验名称",
    ] {
        assert!(!request.contains(value));
    }
    assert_eq!(peer.tick(&right, NOW), None);
    assert!(peer.request.try_recv().is_err());
    sender.accepted(id, "message");
    assert_eq!(sender.tick(&left, NOW), None);
    assert!(sender.push.status().contains("已送达服务"));
    let journal = serde_json::to_string(&batch).unwrap();
    for private in [TOPIC, TOKEN, KEY, id] {
        assert!(!journal.contains(private));
    }
}

fn sync(left: &Desk, right: &mut Desk) {
    let batch = left
        .data()
        .journal
        .since(&right.data().journal.heads())
        .unwrap();
    right.receive(&batch).unwrap();
}

#[test]
fn restart_never_reposts_and_peer_confirmation_clears_only_when_every_member_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(&dir.path().join("writer"));
    let (_, mut remote) = device(&dir.path().join("phone"));
    let mut sender = Phone::start(&p);
    for name in ["read patent", "read thesis"] {
        d.add_once(name, None, NOW, NOW - 1).unwrap();
    }
    let due = d.poll(NOW).unwrap();
    sender.push.reminders(&due, NOW);
    sender.tick(&d, NOW);
    let posted = sender.request();
    let seq = sequence(&posted);
    sender.accepted(seq, "message");
    sender.tick(&d, NOW);
    drop(sender);
    let receipt = p.dir.join("push-state.json");
    assert_eq!(
        fs::metadata(&receipt).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let state = fs::read_to_string(&receipt).unwrap();
    for private in [
        TOPIC,
        TOKEN,
        KEY,
        "patent",
        "thesis",
        &due[0].id,
        &due[0].reminder_id,
        d.device_id(),
    ] {
        assert!(!state.contains(private));
    }
    sync(&d, &mut remote);
    remote.plan(|b| b.acknowledge(&due[0].id, NOW + 1)).unwrap();
    sync(&remote, &mut d);
    let mut restarted = Phone::start(&p);
    assert_eq!(restarted.tick(&d, NOW + 2), None);
    assert!(restarted.request.try_recv().is_err());
    remote
        .plan(|b| b.snooze(&due[1].id, NOW + 60_000, NOW + 3))
        .unwrap();
    sync(&remote, &mut d);
    restarted.tick(&d, NOW + 4);
    let clear = restarted.request();
    assert_eq!(clear,format!("url = \"https://ntfy.sh/{TOPIC}/{seq}/clear\"\nrequest = \"PUT\"\nheader = \"Authorization: Bearer {TOKEN}\"\n"));
    restarted.accepted(seq, "message_clear");
    restarted.tick(&d, NOW + 4);
    assert!(!fs::read_to_string(&receipt).unwrap().contains(seq));
    let later = d.poll(NOW + 60_000).unwrap();
    restarted.push.reminders(&later, NOW + 60_000);
    restarted.tick(&d, NOW + 60_000);
    let second = restarted.request();
    assert_ne!(sequence(&second), seq);
    restarted.accepted(sequence(&second), "message");
}

fn seed(d: &mut Desk, notify_on_target: bool, expiry: Option<i64>) {
    d.save(NOW - 100, |w, at| {
        prices::write(
            "price.add",
            json!({"code":"510300","name":"Private security",
                "direction":"buy_below","target_price":3.95,"thesis":"do not share this",
                "id":"sensitive-rule-id","notify_on_target":notify_on_target,"expires_at_ms":expiry
            }),
            w,
            at,
        )?;
        Ok(())
    })
    .unwrap();
}
fn observed(d: &mut Desk, price: f64, now: i64) -> Delivery {
    d.update_at("market", now, |w| {
        let rule = &mut w.alerts[0];
        let signal = rule.next_signal(price, now - 1000, "sina", now).unwrap();
        rule.trigger(signal, now);
        Ok(Delivery {
            ids: vec![rule.id.clone()],
            title: rule.name.clone(),
            body: format!("{} · {price}", rule.code),
        })
    })
    .unwrap()
}

#[test]
fn equal_price_events_share_an_opaque_sequence_and_mobile_ack_cancels_on_both() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(&dir.path().join("mac"));
    let (p2, mut peer) = device(&dir.path().join("ubuntu"));
    seed(&mut d, false, None);
    sync(&d, &mut peer);
    let mut sender = Phone::start(&p);
    let mut backup = Phone::start(&p2);
    // A network split lets both observers fire. A near price on one side
    // and a reached price on the other are one logical event by default.
    let first = observed(&mut d, 3.98, NOW);
    let other = observed(&mut peer, 3.94, NOW + 3000);
    sender.push.prices(d.data(), &first, NOW);
    backup.push.prices(peer.data(), &other, NOW + 3000);
    sender.tick(&d, NOW);
    backup.tick(&peer, NOW + 3000);
    let posted = sender.request();
    assert_eq!(posted, backup.request());
    let seq = sequence(&posted);
    assert!(posted.ends_with("data-binary = \"1 档价位待确认\"\n"));
    for private in [
        "sensitive-rule-id",
        "3.98",
        "do not share this",
        "Private security",
        &first.body,
        KEY,
        d.device_id(),
    ] {
        assert!(!posted.contains(private));
    }
    let local = fs::read_to_string(p.dir.join("push-state.json")).unwrap();
    for private in [
        TOPIC,
        TOKEN,
        KEY,
        "3.98",
        "Private security",
        "sensitive-rule-id",
        "do not share this",
        d.device_id(),
        p.dir.to_str().unwrap(),
    ] {
        assert!(!local.contains(private));
    }
    sender.accepted(seq, "message");
    backup.accepted(seq, "message");
    sync(&d, &mut peer);
    let at = peer.data().alerts[0].triggered_at_ms.unwrap();
    execute(
        &mut peer,
        Request {
            actor: Some("mobile".into()),
            action: "price.ack".into(),
            params: json!({"id":"sensitive-rule-id","expected_triggered_at_ms":at}),
            ..Default::default()
        },
        NOW + 5000,
    )
    .unwrap();
    sync(&peer, &mut d);
    for (mut phone, desk) in [(sender, &d), (backup, &peer)] {
        phone.tick(desk, NOW + 6000);
        assert!(phone.request().contains(&format!("/{seq}/clear\"")));
        phone.accepted(seq, "message_clear");
        assert_eq!(phone.tick(desk, NOW + 6000), None);
    }
}

#[test]
fn failed_posts_back_off_keep_the_same_sequence_and_stop_after_two_retries() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(dir.path());
    seed(&mut d, false, None);
    let mut sender = Phone::start(&p);
    let event = observed(&mut d, 3.91, NOW);
    sender.push.prices(d.data(), &event, NOW);
    sender.tick(&d, NOW);
    let posted = sender.request();
    sender.finish(Err(()));
    assert_eq!(sender.tick(&d, NOW), Some(NOW + 15_000));
    assert_eq!(sender.tick(&d, NOW + 14_999), Some(NOW + 15_000));
    sender.tick(&d, NOW + 15_000);
    assert_eq!(sender.request(), posted);
    sender.finish(Ok((503, b"do not leak service response".to_vec())));
    assert_eq!(sender.tick(&d, NOW + 15_000), Some(NOW + 75_000));
    assert!(!sender.push.status().contains("leak"));
    sender.tick(&d, NOW + 75_000);
    assert_eq!(sender.request(), posted);
    sender.finish(Err(()));
    assert_eq!(sender.tick(&d, NOW + 75_000), None);
    assert!(sender.push.status().contains("停止重试"));
    assert_eq!(sender.tick(&d, NOW + 300_000), None);
    assert!(sender.request.try_recv().is_err());
}

#[test]
fn target_expiry_before_retry_clears_the_uncertain_post_even_with_no_other_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(dir.path());
    let expiry = NOW + 5000;
    seed(&mut d, false, Some(expiry));
    let mut sender = Phone::start(&p);
    let event = observed(&mut d, 3.91, NOW);
    sender.push.prices(d.data(), &event, NOW);
    sender.tick(&d, NOW);
    let posted = sender.request();
    sender.finish(Err(()));
    assert_eq!(sender.tick(&d, NOW), Some(expiry));
    sender.tick(&d, expiry);
    let clear = sender.request();
    assert_eq!(sequence(&clear), sequence(&posted));
    assert!(clear.contains("request = \"PUT\""));
    sender.accepted(sequence(&posted), "message_clear");
    assert_eq!(sender.tick(&d, NOW + 15_000), None);
    assert!(sender.request.try_recv().is_err());
}

#[test]
fn a_delayed_clear_cannot_remove_a_later_escalation() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(dir.path());
    seed(&mut d, true, None);
    let mut sender = Phone::start(&p);
    let near = observed(&mut d, 3.98, NOW);
    sender.push.prices(d.data(), &near, NOW);
    sender.tick(&d, NOW);
    let first = sender.request();
    sender.accepted(sequence(&first), "message");
    d.save(NOW + 10_000, |w, at| {
        prices::write(
            "price.ack",
            json!({"id":"sensitive-rule-id","expected_triggered_at_ms":NOW}),
            w,
            at,
        )?;
        Ok(())
    })
    .unwrap();
    sender.tick(&d, NOW + 10_000);
    let clear = sender.request();
    assert!(clear.contains("/clear"));
    assert_eq!(sequence(&clear), sequence(&first));
    sender.finish(Err(()));
    assert_eq!(sender.tick(&d, NOW + 10_000), Some(NOW + 25_000));
    let reached = observed(&mut d, 3.93, NOW + 11_000);
    sender.push.prices(d.data(), &reached, NOW + 11_000);
    sender.tick(&d, NOW + 11_000);
    let second = sender.request();
    assert!(!second.contains("/clear"));
    assert_ne!(sequence(&first), sequence(&second));
    sender.accepted(sequence(&second), "message");
    assert_eq!(sender.tick(&d, NOW + 11_000), Some(NOW + 25_000));
    sender.tick(&d, NOW + 25_000);
    assert_eq!(sender.request(), clear);
    sender.accepted(sequence(&first), "message_clear");
    assert_eq!(sender.tick(&d, NOW + 25_000), None);
}

#[test]
fn replaced_state_link_blocks_egress_between_startup_and_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(dir.path());
    let mut sender = Phone::start(&p);
    let other = p.dir.join("other");
    write_json(&other, &json!("unchanged")).unwrap();
    symlink(&other, p.dir.join("push-state.json")).unwrap();
    d.add_once("private", None, NOW, NOW - 1).unwrap();
    sender.push.reminders(&d.poll(NOW).unwrap(), NOW);
    sender.tick(&d, NOW);
    // A local refusal must finish even though no transport is answering.
    sender.completed.recv_timeout(LIMIT).unwrap();
    assert_eq!(sender.tick(&d, NOW), None);
    assert!(sender.push.status().contains("push-state.json"));
    assert!(sender.request.try_recv().is_err());
    assert_eq!(fs::read_to_string(other).unwrap(), "\"unchanged\"");
}

#[test]
fn a_new_alert_is_not_blocked_by_old_clears_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(dir.path());
    let mut cfg = config();
    cfg.as_object_mut().unwrap().remove("token");
    write_json(&p.dir.join("push.json"), &cfg).unwrap();
    let mut sender = Phone::start(&p);
    for offset in [0, 10] {
        d.add_once("appointment", None, NOW + offset, NOW + offset - 1)
            .unwrap();
        let due = d.poll(NOW + offset).unwrap();
        sender.push.reminders(&due, NOW + offset);
        sender.tick(&d, NOW + offset);
        let sent = sender.request();
        assert!(!sent.contains("Authorization"));
        sender.accepted(sequence(&sent), "message");
        sender.tick(&d, NOW + offset);
    }
    drop(sender);
    let active = d
        .data()
        .reminders
        .unacknowledged()
        .into_iter()
        .map(|o| o.id.clone())
        .collect::<Vec<_>>();
    for id in active {
        d.plan(|b| b.acknowledge(&id, NOW + 12)).unwrap();
    }
    let mut restarted = Phone::start(&p);
    d.add_once("HPC", None, NOW + 14, NOW + 13).unwrap();
    let due = d.poll(NOW + 10_000).unwrap();
    restarted.push.reminders(&due, NOW + 10_000);
    restarted.tick(&d, NOW + 10_000);
    let sent = restarted.request();
    assert!(sent.contains("request = \"POST\""));
    restarted.accepted(sequence(&sent), "message");
    restarted.tick(&d, NOW + 10_000);
    let clear = restarted.request();
    assert!(clear.contains("request = \"PUT\""));
    restarted.accepted(sequence(&clear), "message_clear");
}

#[test]
fn redirects_bad_credentials_and_mismatched_receipts_never_count_as_success() {
    for (code, body) in [
        (302, b"https://example.invalid/".to_vec()),
        (403, TOKEN.as_bytes().to_vec()),
        (
            200,
            json!({"event":"message","topic":TOPIC,"sequence_id":"wrong"})
                .to_string()
                .into_bytes(),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (p, mut d) = device(dir.path());
        d.add_once("private", None, NOW, NOW - 1).unwrap();
        let mut sender = Phone::start(&p);
        sender.push.reminders(&d.poll(NOW).unwrap(), NOW);
        sender.tick(&d, NOW);
        let _ = sender.request();
        sender.finish(Ok((code, body)));
        assert_eq!(sender.tick(&d, NOW), None);
        let status = sender.push.status();
        for inappropriate in ["已送达服务", TOPIC, TOKEN, "example.invalid", "wrong"] {
            assert!(!status.contains(inappropriate));
        }
        assert_eq!(sender.tick(&d, NOW + 60_000), None);
        assert!(sender.request.try_recv().is_err());
    }
}

#[test]
fn remote_ack_before_a_scheduled_retry_dismisses_instead_of_republishing() {
    let dir = tempfile::tempdir().unwrap();
    let (p, mut d) = device(&dir.path().join("sender"));
    let (_, mut peer) = device(&dir.path().join("peer"));
    let mut sender = Phone::start(&p);
    d.add_once("private", None, NOW, NOW - 1).unwrap();
    let fired = d.poll(NOW).unwrap();
    sender.push.reminders(&fired, NOW);
    sender.tick(&d, NOW);
    let post = sender.request();
    sender.finish(Err(()));
    assert_eq!(sender.tick(&d, NOW), Some(NOW + 15_000));
    sync(&d, &mut peer);
    peer.plan(|b| b.acknowledge(&fired[0].id, NOW + 1000))
        .unwrap();
    sync(&peer, &mut d);
    sender.tick(&d, NOW + 2000);
    let clear = sender.request();
    assert!(clear.contains("/clear"));
    assert_eq!(sequence(&post), sequence(&clear));
    sender.accepted(sequence(&clear), "message_clear");
    assert_eq!(sender.tick(&d, NOW + 15_000), None);
    assert!(sender.request.try_recv().is_err());
}

fn price_edit(d: &mut Desk, mut changes: serde_json::Value, now: i64) {
    changes["id"] = json!("sensitive-rule-id");
    d.save(now, |w, at| {
        prices::write("price.update", changes, w, at)?;
        Ok(())
    })
    .unwrap();
}

fn price_ack(d: &mut Desk, now: i64) {
    d.save(now, |w, at| {
        let fired = w.alerts[0].triggered_at_ms.unwrap();
        prices::write(
            "price.ack",
            json!({"id":"sensitive-rule-id","expected_triggered_at_ms":fired}),
            w,
            at,
        )?;
        Ok(())
    })
    .unwrap();
}

#[test]
fn policy_changes_on_the_peer_do_not_cancel_retry_or_clear_before_ack() {
    for (old_notify, changes) in [
        (false, json!({"repeat_policy":"once"})),
        (false, json!({"notify_on_target":true})),
        (true, json!({"notify_on_target":false})),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (p, mut d) = device(&dir.path().join("sender"));
        let (_, mut peer) = device(&dir.path().join("peer"));
        seed(&mut d, old_notify, None);
        let mut sender = Phone::start(&p);
        let event = observed(&mut d, 3.93, NOW);
        sender.push.prices(d.data(), &event, NOW);
        sender.tick(&d, NOW);
        let post = sender.request();
        sender.finish(Err(()));
        assert_eq!(sender.tick(&d, NOW), Some(NOW + 15_000));
        sync(&d, &mut peer);
        price_edit(&mut peer, changes, NOW + 1000);
        sync(&peer, &mut d);
        assert!(d.data().alerts[0].outstanding(NOW + 2000));
        assert_eq!(sender.tick(&d, NOW + 2000), Some(NOW + 15_000));
        sender.tick(&d, NOW + 15_000);
        assert_eq!(sender.request(), post);
        sender.accepted(sequence(&post), "message");
        sender.tick(&d, NOW + 15_000);
        drop(sender);
        let mut restarted = Phone::start(&p);
        assert_eq!(restarted.tick(&d, NOW + 16_000), None);
        assert_eq!(restarted.push.status(), "已启用");
        price_ack(&mut peer, NOW + 17_000);
        sync(&peer, &mut d);
        restarted.tick(&d, NOW + 18_000);
        let clear = restarted.request();
        assert!(clear.contains("/clear"));
        assert_eq!(sequence(&clear), sequence(&post));
        restarted.accepted(sequence(&post), "message_clear");
        assert_eq!(restarted.tick(&d, NOW + 18_000), None);
    }
}

#[test]
fn policy_edits_after_peer_quote_reconciliation_do_not_erase_a_shared_notification() {
    for (first_price, second_price, changes, next_day) in [
        (3.98, 3.92, json!({"repeat_policy":"once"}), false),
        (3.92, 3.98, json!({"repeat_policy":"once"}), false),
        (3.92, 3.98, json!({"notify_on_target":true}), false),
        (3.92, 3.98, json!({"repeat_policy":"daily_once"}), true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (p, mut d) = device(&dir.path().join("a"));
        let (p2, mut other) = device(&dir.path().join("b"));
        seed(&mut d, false, None);
        if next_day {
            price_edit(&mut d, json!({"repeat_policy":"once"}), NOW - 1);
        }
        let later = NOW + if next_day { 86_400_000 } else { 0 };
        sync(&d, &mut other);
        let mut a = Phone::start(&p);
        let mut b = Phone::start(&p2);
        for (desk, phone, price, now) in [
            (&mut d, &mut a, first_price, NOW),
            (&mut other, &mut b, second_price, later + 2000),
        ] {
            let event = observed(desk, price, now);
            phone.push.prices(desk.data(), &event, now);
            phone.tick(desk, now);
        }
        let shared = a.request();
        assert_eq!(shared, b.request());
        a.accepted(sequence(&shared), "message");
        b.accepted(sequence(&shared), "message");
        sync(&d, &mut other);
        sync(&other, &mut d);
        price_edit(&mut d, changes, later + 3000);
        sync(&d, &mut other);
        for (phone, desk) in [(&mut a, &d), (&mut b, &other)] {
            phone.tick(desk, later + 4000);
            assert_eq!(phone.push.status(), "摘要已送达服务");
        }
        price_ack(&mut other, later + 5000);
        sync(&other, &mut d);
        for (phone, desk) in [(&mut a, &d), (&mut b, &other)] {
            phone.tick(desk, later + 6000);
            let clear = phone.request();
            assert!(clear.contains("/clear"));
            assert_eq!(sequence(&shared), sequence(&clear));
            phone.accepted(sequence(&shared), "message_clear");
        }
    }
}

#[test]
fn an_actual_new_price_event_replaces_the_correct_pending_batch_and_disable_clears_it() {
    for (changes, price, delay) in [
        // The escalation quote predates the first trigger but follows its quote.
        (json!({"notify_on_target":true}), 3.91, 500),
        (json!({"target_price":4.0}), 3.98, 10_000),
        (json!({"repeat_policy":"every30_min"}), 3.98, 1_810_000),
        (json!({"repeat_policy":"daily_once"}), 3.98, 86_400_000),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (p, mut d) = device(dir.path());
        seed(&mut d, false, None);
        let mut sender = Phone::start(&p);
        let first = observed(&mut d, 3.98, NOW);
        sender.push.prices(d.data(), &first, NOW);
        sender.tick(&d, NOW);
        let post = sender.request();
        sender.accepted(sequence(&post), "message");
        sender.tick(&d, NOW);
        price_edit(&mut d, changes, NOW + 100);
        let new = observed(&mut d, price, NOW + delay);
        sender.push.prices(d.data(), &new, NOW + delay);
        sender.tick(&d, NOW + delay);
        let second = sender.request();
        assert!(!second.contains("/clear"));
        assert_ne!(sequence(&second), sequence(&post));
        sender.accepted(sequence(&second), "message");
        sender.tick(&d, NOW + delay);
        let clear = sender.request();
        assert!(clear.contains("/clear"));
        assert_eq!(sequence(&post), sequence(&clear));
        sender.accepted(sequence(&clear), "message_clear");
        sender.tick(&d, NOW + delay);
        price_edit(&mut d, json!({"is_enabled":false}), NOW + delay + 1000);
        sender.tick(&d, NOW + delay + 1000);
        let removed = sender.request();
        assert!(removed.contains("/clear"));
        assert_eq!(sequence(&removed), sequence(&second));
        sender.accepted(sequence(&removed), "message_clear");
        sender.tick(&d, NOW + delay + 1000);
        let local = fs::read_to_string(p.dir.join("push-state.json")).unwrap();
        assert!(!local.contains(sequence(&second)));
    }
}
