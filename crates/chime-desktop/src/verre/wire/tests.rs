use super::*;
use serde_json::{json, Value};
use std::{net::TcpListener, thread};

fn exchange(socket: &mut TcpStream, route: &str, reply: Value) {
    let mut reader = BufReader::new(&mut *socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.starts_with(route));
    let mut size = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert!(!line.is_empty());
        if line == "\r\n" {
            break;
        }
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            size = n.trim().parse().unwrap();
        }
    }
    if route.starts_with("POST") {
        let mut payload = vec![0; size];
        reader.read_exact(&mut payload).unwrap();
        assert!(
            serde_json::from_slice::<Value>(&payload).unwrap() == json!({"token":"b".repeat(64)})
        );
    }
    let body = reply.to_string();
    write!(
        socket,
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn serve(listener: &TcpListener, login: bool) -> tungstenite::WebSocket<TcpStream> {
    serve_version(listener, login, "0.8.7")
}

fn serve_version(
    listener: &TcpListener,
    login: bool,
    version: &str,
) -> tungstenite::WebSocket<TcpStream> {
    let (mut socket, _) = listener.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    exchange(
        &mut socket,
        "GET /api/health ",
        json!({"ok":true,"version":version}),
    );
    if login {
        exchange(
            &mut socket,
            "POST /api/auth/local ",
            json!({"remoteClient":false, "session":"a".repeat(64)}),
        );
    }
    let mut ws = tungstenite::accept(socket).unwrap();
    let req = ws.read().unwrap();
    let msg: Value = serde_json::from_slice(&req.into_data()).unwrap();
    assert!(
        msg == json!({
            "id":1, "method":"app.hello", "params":{
                "clientName":"Chime", "protocolVersion":1, "session":"a".repeat(64)
            }
        })
    );
    ws
}

fn send(ws: &mut tungstenite::WebSocket<TcpStream>, msg: Value) {
    ws.send(Message::text(msg.to_string())).unwrap();
}

fn active(ws: &mut tungstenite::WebSocket<TcpStream>, id: u64, threads: Vec<Value>) {
    let msg = ws.read().unwrap().into_data();
    assert!(
        serde_json::from_slice::<Value>(&msg).unwrap()
            == json!({
                "id":id, "method":"threads.active", "params":{}
            })
    );
    send(
        ws,
        json!({"id":id,"result":{"threads":threads,"nextCursor":null}}),
    );
}

fn summary(status: &str) -> Value {
    json!({
        "id":"fake", "agentId":"codex", "title":"private", "preview":"private", "status":status,
        "parent":null,"internal":false,"archived":false,
        "unseenFailureId":(status == "error").then_some("fixture"),"openQuestion":false
    })
}

fn local(listener: &TcpListener) -> Access {
    Access::Local(Session {
        port: listener.local_addr().unwrap().port(),
        session: "a".repeat(64),
    })
}

#[cfg(unix)]
#[test]
#[ignore = "one synthetic Verre connection for a disposable benchmark profile"]
fn local_verre_benchmark() {
    let path = std::path::PathBuf::from(
        std::env::var_os("CHIME_VERRE_FIXTURE").expect("CHIME_VERRE_FIXTURE required"),
    );
    assert!(
        path.is_absolute() && path.read_dir().unwrap().next().is_none(),
        "provide a new empty benchmark directory"
    );
    benchmark(&path, || println!("Local Verre fixture ready"));
}

#[cfg(unix)]
fn benchmark(path: &std::path::Path, ready: impl FnOnce()) {
    use crate::verre::auth;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let Access::Local(fake) = local(&listener) else {
        unreachable!()
    };
    auth::save(path, &fake).unwrap();
    ready();
    let mut ws = serve(&listener, false);
    ws.get_ref()
        .set_read_timeout(Some(Duration::from_secs(75)))
        .unwrap();
    send(
        &mut ws,
        json!({"id":1,"result":{"version":"0.8.7","remoteClient":false,"protocolVersion":1}}),
    );
    active(&mut ws, 2, vec![summary("running")]);
    send(
        &mut ws,
        json!({"event":"thread.completed","data":{"thread":summary("idle")}}),
    );
    let mut running = summary("running");
    running["id"] = json!("synthetic-next");
    let mut question = summary("idle");
    question["openQuestion"] = json!(true);
    let mut id = 3;
    while let Ok(Message::Text(request)) = ws.read() {
        let value: Value = serde_json::from_str(&request).unwrap();
        assert!(value == json!({"id":id,"method":"threads.active","params":{}}));
        send(
            &mut ws,
            json!({"id":id,"result":{"threads":[running,question],"nextCursor":null}}),
        );
        id += 1;
    }
    if auth::load(path)
        .unwrap()
        .is_some_and(|s| s.port == fake.port && s.session == fake.session)
    {
        auth::forget(path).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn benchmark_fixture_exposes_only_synthetic_counts_and_removes_its_grant_on_exit() {
    use crate::verre::{auth, Monitor};
    use crate::{calendar::now_ms, Chime, Profile};
    use std::sync::mpsc;
    let dir = auth::private_test_dir();
    let path = dir.path().to_owned();
    let (tx, rx) = mpsc::channel();
    let ready = tx.clone();
    let server = thread::spawn(move || benchmark(&path, || ready.send(()).unwrap()));
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut monitor = Monitor::default();
    monitor.restore(
        dir.path(),
        cpui::Waker::new(move || {
            let _ = tx.send(());
        }),
    );
    loop {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        if monitor.poll(dir.path()) {
            break;
        }
    }
    assert_eq!(monitor.completed, 1);
    let state = monitor.summary().unwrap();
    assert_eq!((state.running_count, state.question_count), (1, 1));
    let profile = Profile::local(dir.path().to_owned());
    let desk = profile.open(now_ms()).unwrap();
    let mut app = Chime::new(desk, profile, None);
    app.verre = monitor;
    app.panel.show_verre();
    let mut ctx = cpui::Context::new(crate::ui::light());
    let mut surface = cpui::Offscreen::new(480., 550., 1.).unwrap();
    ctx.frame(&mut surface, &mut app);
    let tree = ctx.accessibility();
    let labels = tree
        .nodes
        .iter()
        .flat_map(|(_, node)| [node.label(), node.value()])
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(labels.contains("运行 1 · 新完成 1 · 待回答 1"));
    assert!(labels.contains("待回答　Codex #1"));
    assert!(labels.contains("运行中　Codex #2"));
    assert!(!labels.contains("private") && !labels.contains("synthetic"));
    let button = tree
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("已阅 1 次完成"))
        .unwrap()
        .1
        .bounds()
        .unwrap();
    ctx.input.pointer = Some((
        ((button.x0 + button.x1) / 2.) as f32,
        ((button.y0 + button.y1) / 2.) as f32,
    ));
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(&mut surface, &mut app);
    ctx.input.released = true;
    ctx.input.down = false;
    ctx.frame(&mut surface, &mut app);
    assert_eq!(app.verre.completed, 0);
    assert_eq!(app.verre.summary().unwrap().question_count, 1);
    drop(app);
    server.join().unwrap();
    assert!(auth::load(dir.path()).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn background_reconnects_with_the_exchanged_session_and_forgetting_stops_it() {
    use crate::verre::{auth, Monitor};
    use cpui::Waker;
    use std::sync::mpsc;

    let dir = auth::private_test_dir();
    let path = dir.path();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (drop_first, drop_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        for login in [true, false] {
            let mut ws = serve(&listener, login);
            send(
                &mut ws,
                json!({"id":1,"result":{"version":"0.8.7","remoteClient":false,"protocolVersion":1}}),
            );
            active(&mut ws, 2, vec![summary("running")]);
            if login {
                drop_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                ws.close(None).unwrap();
            } else {
                assert!(ws.read().is_err());
            }
        }
    });
    let (tx, rx) = mpsc::channel();
    let wake = Waker::new(move || {
        let _ = tx.send(());
    });
    let mut monitor = Monitor::default();
    monitor.restore(path, wake.clone());
    assert!(!monitor.enabled());
    let link = format!("http://127.0.0.1:{port}/#token={}", "b".repeat(64));
    monitor.connect(&link, true, wake);
    let mut wait_for = |online| loop {
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!monitor.poll(path));
        if monitor.summary().is_some() == online {
            break;
        }
    };
    wait_for(true);
    assert!(auth::load(path).unwrap().unwrap().session == "a".repeat(64));
    drop_first.send(()).unwrap();
    wait_for(false);
    wait_for(true);
    assert_eq!(monitor.online_port(), Some(port));
    monitor.disconnect(path);
    assert_eq!(monitor.online_port(), None);
    assert!(!monitor.enabled());
    assert!(auth::load(path).unwrap().is_none());
    server.join().unwrap();
}

#[test]
fn verre_0810_read_only_connection_handles_extra_flags_without_inferring_approval() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut access = local(&listener);
    let server = thread::spawn(move || {
        let mut ws = serve_version(&listener, false, "0.8.10");
        send(
            &mut ws,
            json!({"id":1,"result":{"version":"0.8.10","remoteClient":false,"protocolVersion":1}}),
        );
        let mut waiting = summary("awaiting_input");
        waiting["autoDeny"] = json!(false);
        active(&mut ws, 2, vec![waiting]);
        ws.close(None).unwrap();
    });
    let mut states = Vec::new();
    let result = listen(&mut access, &Link::default(), |event, _| states.push(event));
    assert_eq!(result, Err(Fault::Offline));
    server.join().unwrap();
    assert!(
        matches!(&states[..], [Event::State(s)] if s.pending_count == 1 && s.question_count == 0)
    );
}

#[test]
fn rejected_or_wrong_version_connections_do_not_disclose_status_or_request_active_threads() {
    for expected in [Fault::Incompatible, Fault::Denied] {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut access = local(&listener);
        let server = thread::spawn(move || {
            let mut socket = if expected == Fault::Incompatible {
                let (mut socket, _) = listener.accept().unwrap();
                exchange(
                    &mut socket,
                    "GET /api/health ",
                    json!({"ok":true,"version":"0.8.6"}),
                );
                socket
            } else {
                let mut ws = serve(&listener, false);
                send(
                    &mut ws,
                    json!({"id":1,"error":{"code":"unauthorized","message":"private"}}),
                );
                ws.into_inner()
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        });
        assert_eq!(
            listen(&mut access, &Link::default(), |_, _| panic!(
                "unexpected update"
            )),
            Err(expected)
        );
        server.join().unwrap();
    }
}

#[test]
fn resync_during_an_active_request_refetches_even_if_the_inflight_reply_is_empty() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut access = local(&listener);
    let server = thread::spawn(move || {
        let mut ws = serve(&listener, false);
        send(
            &mut ws,
            json!({"id":1, "result":{"version":"0.8.7", "remoteClient":false,"protocolVersion":1}}),
        );
        send(&mut ws, json!({"event":"app.resync","data":{}}));
        active(&mut ws, 2, vec![]);
        active(&mut ws, 3, vec![summary("error")]);
        ws.close(None).unwrap();
    });
    let mut notices = Vec::new();
    let result = listen(&mut access, &Link::default(), |event, _| {
        notices.push(event)
    });
    server.join().unwrap();
    assert_eq!(result, Err(Fault::Offline));
    assert!(matches!(&notices[..], [Event::Resync, Event::State(last)] if last.failed_count == 1));
}

#[test]
fn read_only_protocol_counts_only_explicit_completed_root_turns_and_refreshes_after_updates() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let mut ws = serve(&listener, true);
        send(
            &mut ws,
            json!({"id":1, "result":{"version":"0.8.7", "remoteClient":false,"protocolVersion":1}}),
        );
        active(&mut ws, 2, vec![summary("running")]);
        let mut child = summary("idle");
        child["parent"] = json!({"threadId":"fake-root"});
        send(
            &mut ws,
            json!({"event":"thread.completed","data":{"thread":child}}),
        );
        for _ in 0..2 {
            send(
                &mut ws,
                json!({"event":"thread.completed","data":{"thread":summary("idle")}}),
            );
        }
        send(
            &mut ws,
            json!({"event":"threads.upserted","data":{"threads":[summary("idle")]}}),
        );
        active(&mut ws, 3, vec![summary("awaiting_input")]);
        ws.close(None).unwrap();
    });
    let mut access = Access::Launch {
        port,
        token: "b".repeat(64),
    };
    let mut notices = Vec::new();
    let result = listen(&mut access, &Link::default(), |event, _| {
        notices.push(event)
    });
    server.join().unwrap();
    assert_eq!(result, Err(Fault::Offline));
    assert!(matches!(access, Access::Local(_)));
    assert!(matches!(&notices[..], [
        Event::State(first), Event::Completed, Event::Completed, Event::State(last)
    ] if first.running_count == 1 && last.pending_count == 1));
}

// Explicit opt-in only. Start a fresh adapter-free upstream binary in a private
// home. Never inspect the running user's Verre or print the one-use launch URL.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "Requires CHIME_VERRE_TEST_BIN pointing to a trusted adapter-free Verre CLI"]
fn upstream_verre_empty_session_and_disconnect() {
    with_empty_verre(None);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "benchmarks only: start an isolated adapter-free CLI until stdin closes"]
fn upstream_verre_benchmark() {
    let dir = std::path::PathBuf::from(std::env::var_os("CHIME_VERRE_FIXTURE").unwrap());
    assert!(dir.is_absolute() && dir.read_dir().unwrap().next().is_none());
    with_empty_verre(Some(&dir));
}

#[cfg(target_os = "macos")]
fn with_empty_verre(grant: Option<&std::path::Path>) {
    use crate::verre::{auth, Monitor};
    use std::{
        process::{Child, Command, Stdio},
        sync::mpsc,
    };
    struct Peer(Child);
    impl Drop for Peer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let cli =
        std::path::PathBuf::from(std::env::var_os("CHIME_VERRE_TEST_BIN").expect("test CLI path"));
    assert!(cli.is_absolute() && cli.is_file());
    let dir = auth::private_test_dir();
    let chime = auth::private_test_dir();
    let start = |port: u16| {
        Peer(
            Command::new(&cli)
                .env_clear()
                .current_dir(dir.path())
                .env("HOME", dir.path())
                .env("TMPDIR", dir.path())
                .env("VERRE_HOME", dir.path().join("sandbox"))
                .args(["serve", "--port", &port.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("start private Verre peer"),
        )
    };
    let mut peer = start(0);
    let output = peer.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let read = thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(output.take(1024)).read_line(&mut line);
        let _ = tx.send(line);
    });
    let url = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("no local Verre URL");
    read.join().unwrap();
    assert!(url.starts_with("http://127.0.0.1:") && url.contains("/#token="));
    let port = Access::parse(&url).unwrap().port();
    let mut client = Monitor::default();
    let (tx, rx) = mpsc::channel();
    client.connect(
        url.trim(),
        grant.is_some(),
        cpui::Waker::new(move || {
            let _ = tx.send(());
        }),
    );
    drop(url);
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let dir = grant.unwrap_or_else(|| chime.path());
    assert!(!client.poll(dir));
    assert!(client.summary().is_some(), "{}", client.status());
    assert_eq!(client.status(), "已连接 · 暂无活跃会话");
    if grant.is_some() {
        assert!(auth::load(dir).unwrap().is_some());
        drop(client);
        println!("Local Verre fixture ready");
        std::io::stdout().flush().unwrap();
        assert_eq!(std::io::stdin().read(&mut [0u8; 1]).unwrap(), 0);
        auth::forget(dir).unwrap();
        assert!(peer.0.try_wait().unwrap().is_none());
        return;
    }
    assert!(auth::load(chime.path()).unwrap().is_none());
    drop(peer);
    rx.recv_timeout(Duration::from_secs(8)).unwrap();
    client.poll(chime.path());
    assert!(client.summary().is_none());
    assert_eq!(client.pet_label().as_deref(), Some("Verre 断连"));
    assert_eq!(client.completed, 0);
    // Handoff from the CLI to another instance on the same home and port.
    // Keep the original Chime client alive and never read the second URL.
    let _replacement = start(port);
    let until = Instant::now() + Duration::from_secs(12);
    while client.summary().is_none() {
        rx.recv_timeout(until.saturating_duration_since(Instant::now()))
            .expect("Verre did not reconnect");
        assert!(!client.poll(chime.path()));
    }
    assert_eq!(client.status(), "已连接 · 暂无活跃会话");
    assert_eq!(client.completed, 0);
    assert!(auth::load(chime.path()).unwrap().is_none());
    client.disconnect(chime.path());
}
