//! Synthetic receiver on a dedicated Xvfb server, never the desktop display.
use super::{Outbound, Release};
use crate::tools::shelf::Shelf;
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, Event},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
    COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE,
};

struct Receiver {
    conn: RustConnection,
    origin: Window,
    target: Window,
}
impl Receiver {
    fn open() -> Self {
        let display =
            std::env::var("CHIME_DND_TEST_DISPLAY").expect("请用 xvfb-run 在独立测试桌面执行");
        assert_eq!(std::env::var("DISPLAY").unwrap(), display);
        let (conn, screen) = RustConnection::connect(Some(&display)).unwrap();
        let root = conn.setup().roots[screen].root;
        let make = |parent, x, y| {
            let id = conn.generate_id().unwrap();
            conn.create_window(
                COPY_DEPTH_FROM_PARENT,
                id,
                parent,
                x,
                y,
                160,
                150,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new(),
            )
            .unwrap()
            .check()
            .unwrap();
            conn.map_window(id).unwrap().check().unwrap();
            id
        };
        let origin = make(root, 80, 10);
        let frame = make(root, 300, 100);
        let target = make(frame, 10, 10);
        let this = Self {
            conn,
            origin,
            target,
        };
        this.conn
            .change_property32(
                PropMode::REPLACE,
                target,
                this.atom("XdndAware"),
                AtomEnum::ATOM,
                &[5],
            )
            .unwrap()
            .check()
            .unwrap();
        this
    }
    fn atom(&self, name: &str) -> Atom {
        self.conn
            .intern_atom(false, name.as_bytes())
            .unwrap()
            .reply()
            .unwrap()
            .atom
    }
    fn offer(&self, paths: Vec<std::path::PathBuf>) -> Outbound {
        let mut outgoing = Outbound::default();
        outgoing
            .start(
                Release {
                    window: self.origin,
                    x: 245,
                    y: 123,
                },
                paths,
                cpui::Waker::new(|| {}),
            )
            .unwrap();
        outgoing
    }
    fn reply(&self, source: Window, name: &str, flags: [u32; 4]) {
        let [b, c, d, e] = flags;
        let msg = ClientMessageEvent::new(32, source, self.atom(name), [self.target, b, c, d, e]);
        self.conn
            .send_event(false, source, EventMask::NO_EVENT, msg)
            .unwrap();
        self.conn.flush().unwrap();
    }
}

#[test]
#[ignore = "requires a dedicated Xvfb display"]
fn xvfb_accepts_copy_of_selected_files_with_escaped_uris() {
    let receiver = Receiver::open();
    let c = &receiver.conn;
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("a b.pdf");
    let second = root.path().join("paper/星#1");
    let third = root.path().join("excluded");
    std::fs::create_dir(second.parent().unwrap()).unwrap();
    for path in [&first, &second, &third] {
        std::fs::write(path, b"kept").unwrap();
    }
    let mut shelf = Shelf::default();
    shelf.add(std::slice::from_ref(&first));
    shelf.add(&[second.clone(), third.clone()]);
    shelf.entries[0].selected = true;
    shelf.entries[1].selected = true;
    let mut outgoing = receiver.offer(shelf.batch());
    let mut source = NONE;
    let copy = receiver.atom("XdndActionCopy");
    let selection = receiver.atom("XdndSelection");
    let uris = receiver.atom("text/uri-list");
    let mut delivered = false;
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        match c.poll_for_event().unwrap() {
            Some(Event::ClientMessage(e)) => {
                let data = e.data.as_data32();
                assert_eq!(e.window, receiver.target);
                if e.type_ == receiver.atom("XdndEnter") {
                    assert_eq!(data[1], 5 << 24);
                    assert_eq!(data[2], uris);
                    source = data[0];
                } else if e.type_ == receiver.atom("XdndPosition") {
                    assert_ne!(source, NONE);
                    assert_eq!(data[0], source);
                    assert_eq!(data[2], (325 << 16) | 133);
                    assert_eq!(data[4], copy);
                    receiver.reply(source, "XdndStatus", [1, 0, 0, copy]);
                } else if e.type_ == receiver.atom("XdndDrop") {
                    assert_eq!(data[0], source);
                    c.convert_selection(receiver.target, selection, uris, uris, CURRENT_TIME)
                        .unwrap();
                    c.flush().unwrap();
                }
            }
            Some(Event::SelectionNotify(event)) => {
                assert_eq!(event.property, uris);
                let property = c
                    .get_property(true, receiver.target, uris, uris, 0, 32768)
                    .unwrap()
                    .reply()
                    .unwrap();
                let dir = root.path().display();
                let expected =
                    format!("file://{dir}/a%20b.pdf\r\nfile://{dir}/paper/%E6%98%9F%231\r\n");
                assert_eq!(property.value, expected.as_bytes());
                delivered = true;
                receiver.reply(source, "XdndFinished", [1, copy, 0, 0]);
            }
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
        if let Some(result) = outgoing.poll() {
            result.unwrap();
            assert!(delivered);
            assert_eq!(
                c.get_selection_owner(selection)
                    .unwrap()
                    .reply()
                    .unwrap()
                    .owner,
                NONE
            );
            for path in [first, second, third] {
                assert_eq!(std::fs::read(path).unwrap(), b"kept");
            }
            return;
        }
    }
    panic!("X11 文件接收端未完成");
}

#[test]
#[ignore = "requires a dedicated Xvfb display"]
fn xvfb_a_move_only_target_cannot_take_a_copy_before_accepting() {
    let r = Receiver::open();
    let c = &r.conn;
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut outgoing = r.offer(vec![file.path().to_path_buf()]);
    let uris = r.atom("text/uri-list");
    let mut source = NONE;
    let mut denied = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        match c.poll_for_event().unwrap() {
            Some(Event::ClientMessage(e)) if e.type_ == r.atom("XdndPosition") => {
                source = e.data.as_data32()[0];
                c.convert_selection(r.target, r.atom("XdndSelection"), uris, uris, CURRENT_TIME)
                    .unwrap();
                c.flush().unwrap();
            }
            Some(Event::SelectionNotify(event)) => {
                assert_eq!(event.property, NONE, "文件列表只能交给明确接受复制的目标");
                denied = true;
                r.reply(source, "XdndStatus", [1, 0, 0, r.atom("XdndActionMove")]);
            }
            Some(Event::ClientMessage(e)) if e.type_ == r.atom("XdndDrop") => {
                panic!("不能要求移动文件")
            }
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
        if let Some(result) = outgoing.poll() {
            assert!(result.is_err() && denied && file.path().exists());
            return;
        }
    }
    panic!("未能及时拒绝移动");
}

#[test]
#[ignore = "requires a dedicated Xvfb display"]
fn xvfb_unresponsive_destination_times_out_and_releases_the_transfer() {
    let r = Receiver::open();
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut outgoing = r.offer(vec![file.path().to_path_buf()]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(result) = outgoing.poll() {
            assert!(result.unwrap_err().contains("超时"));
            assert!(file.path().exists());
            assert_eq!(
                r.conn
                    .get_selection_owner(r.atom("XdndSelection"))
                    .unwrap()
                    .reply()
                    .unwrap()
                    .owner,
                NONE
            );
            assert!(outgoing.poll().is_none());
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("对方没有回应时仍在等待");
}

#[test]
#[ignore = "requires a dedicated Xvfb display"]
fn xvfb_unsupported_target_suggests_paste_without_claiming_the_file_selection() {
    let r = Receiver::open();
    r.conn
        .delete_property(r.target, r.atom("XdndAware"))
        .unwrap()
        .check()
        .unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut outgoing = r.offer(vec![file.path().to_path_buf()]);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(result) = outgoing.poll() {
            assert!(result.unwrap_err().contains("粘贴"));
            assert!(file.path().exists());
            assert_eq!(
                r.conn
                    .get_selection_owner(r.atom("XdndSelection"))
                    .unwrap()
                    .reply()
                    .unwrap()
                    .owner,
                NONE
            );
            assert!(r.conn.poll_for_event().unwrap().is_none());
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("不支持文件拖放的窗口没有及时结束");
}
