//! X11/XWayland. XFixes observes new CLIPBOARD ownership only (never PRIMARY).
//! No shell commands, temporary files or dependency on a clipboard manager.
use super::{
    history::MAX_BYTES,
    monitor::{private_owner, read_public},
    shelf::file_lists,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{
        xfixes::{ConnectionExt as _, SelectionEventMask, SelectionNotifyEvent as Change},
        xproto::{
            Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, GetPropertyReply,
            SelectionNotifyEvent, Window, WindowClass, SELECTION_NOTIFY_EVENT,
        },
        Event,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
    COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE,
};

type XResult<T> = Result<T, Box<dyn std::error::Error>>;

struct Board {
    conn: RustConnection,
    window: Window,
    clipboard: Atom,
    targets: Atom,
    pending: Option<Change>,
}

impl Board {
    fn connect() -> XResult<Self> {
        let (conn, screen) = RustConnection::connect(None)?;
        let window = conn.generate_id()?;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            conn.setup().roots[screen].root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new(),
        )?
        .check()?;
        let clipboard = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        let targets = conn.intern_atom(false, b"TARGETS")?.reply()?.atom;
        Ok(Self {
            conn,
            window,
            clipboard,
            targets,
            pending: None,
        })
    }

    fn owner(&self) -> XResult<Window> {
        Ok(self
            .conn
            .get_selection_owner(self.clipboard)?
            .reply()?
            .owner)
    }

    fn watch() -> XResult<Self> {
        let board = Self::connect()?;
        board.conn.xfixes_query_version(2, 0)?.reply()?;
        board
            .conn
            .xfixes_select_selection_input(
                board.window,
                board.clipboard,
                SelectionEventMask::SET_SELECTION_OWNER,
            )?
            .check()?;
        Ok(board)
    }

    fn poll(&mut self) -> XResult<Option<String>> {
        while let Some(event) = self.conn.poll_for_event()? {
            if let Event::XfixesSelectionNotify(change) = event {
                self.pending = Some(change);
            }
        }
        let Some(change) = self.pending.take() else {
            return Ok(None);
        };
        if change.owner == NONE || self.owner()? != change.owner {
            return Ok(None);
        }

        // WM_CLASS is a program identifier, never the window title or its contents.
        let Ok(class) = self
            .conn
            .get_property(
                false,
                change.owner,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                0,
                256,
            )?
            .reply()
        else {
            return Ok(None);
        };
        if class.bytes_after > 0 || private_owner(&class.value) {
            return Ok(None);
        }
        let Some(types) = self.request(change, self.targets, 256)? else {
            return Ok(None);
        };
        if types.type_ != u32::from(AtomEnum::ATOM) {
            return Ok(None);
        }
        let Some(atoms) = types.value32() else {
            return Ok(None);
        };
        let mut formats = Vec::new();
        let mut text = None;
        for atom in atoms {
            let name = self.conn.get_atom_name(atom)?.reply()?.name;
            let Ok(name) = String::from_utf8(name) else {
                return Ok(None);
            };
            if name == "UTF8_STRING"
                || (text.is_none()
                    && matches!(
                        name.as_str(),
                        "text/plain;charset=utf-8" | "text/plain;charset=UTF-8" | "text/plain"
                    ))
            {
                text = Some(atom);
            }
            formats.push(name);
        }
        Ok(read_public(formats.iter().map(String::as_str), || {
            let text = text?;
            if self.owner().ok()? != change.owner {
                return None;
            }
            let data = self.request(change, text, MAX_BYTES).ok()??;
            if data.type_ != text || data.format != 8 || self.owner().ok()? != change.owner {
                return None;
            }
            String::from_utf8(data.value).ok()
        }))
    }

    // Keep the original selection timestamp throughout both conversions.
    // Abandon stale, oversized and incremental transfers without retrying.
    fn request(
        &mut self,
        change: Change,
        target: Atom,
        limit: usize,
    ) -> XResult<Option<GetPropertyReply>> {
        let conn = &self.conn;
        conn.convert_selection(
            self.window,
            self.clipboard,
            target,
            target,
            change.selection_timestamp,
        )?;
        conn.flush()?;
        let deadline = Instant::now() + Duration::from_millis(250);
        while Instant::now() < deadline {
            match conn.poll_for_event()? {
                Some(Event::XfixesSelectionNotify(next)) => {
                    self.pending = Some(next);
                    return Ok(None);
                }
                Some(Event::SelectionNotify(reply))
                    if reply.requestor == self.window
                        && reply.selection == self.clipboard
                        && reply.target == target
                        && reply.time == change.selection_timestamp =>
                {
                    if reply.property != target {
                        return Ok(None);
                    }
                    let data = conn
                        .get_property(
                            true,
                            self.window,
                            target,
                            AtomEnum::ANY,
                            0,
                            (limit / 4) as u32,
                        )?
                        .reply()?;
                    if data.bytes_after != 0 {
                        conn.delete_property(self.window, target)?;
                        return Ok(None);
                    }
                    return Ok(Some(data));
                }
                None => std::thread::sleep(Duration::from_millis(5)),
                _ => {}
            }
        }
        Ok(None)
    }
}

pub(super) fn open() -> Result<impl FnMut() -> Result<Option<String>, ()>, ()> {
    let mut board = Board::watch().map_err(|_| ())?;
    Ok(move || board.poll().map_err(|_| ()))
}

pub(crate) fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
    let (uris, gnome) = file_lists(paths).ok_or("文件列表过长，请分批复制")?;
    serve(&[
        ("text/uri-list", &uris),
        ("x-special/gnome-copied-files", &gnome),
    ])
    .map_err(|_| "无法连接 X11 剪贴板，请复制路径或打开目录".into())
}

pub(super) fn copy_text(text: &str) -> Result<(), String> {
    serve(&[
        ("UTF8_STRING", text),
        ("text/plain;charset=utf-8", text),
        ("x-kde-passwordManagerHint", "secret"),
    ])
    .map_err(|_| "无法复制到本机剪贴板".into())
}

fn serve(formats: &[(&str, &str)]) -> XResult<()> {
    let board = Board::connect()?;
    let conn = &board.conn;
    let mut targets = vec![board.targets];
    let mut payloads = Vec::new();
    for &(name, data) in formats {
        let atom = conn.intern_atom(false, name.as_bytes())?.reply()?.atom;
        targets.push(atom);
        payloads.push((atom, data.to_owned()));
    }
    conn.set_selection_owner(board.window, board.clipboard, CURRENT_TIME)?
        .check()?;
    if board.owner()? != board.window {
        return Err("clipboard unavailable".into());
    }

    // X11 owners serve data until another app copies something or Chime exits.
    std::thread::Builder::new()
        .name("chime-selection".into())
        .spawn(move || {
            let conn = &board.conn;
            while let Ok(event) = conn.wait_for_event() {
                let req = match event {
                    Event::SelectionClear(_) => break,
                    Event::SelectionRequest(req) if req.selection == board.clipboard => req,
                    _ => continue,
                };
                let property = if req.property == NONE {
                    req.target
                } else {
                    req.property
                };
                let accepted = if req.target == board.targets {
                    conn.change_property32(
                        x11rb::protocol::xproto::PropMode::REPLACE,
                        req.requestor,
                        property,
                        AtomEnum::ATOM,
                        &targets,
                    )
                    .is_ok()
                } else if let Some((_, data)) =
                    payloads.iter().find(|(target, _)| req.target == *target)
                {
                    conn.change_property8(
                        x11rb::protocol::xproto::PropMode::REPLACE,
                        req.requestor,
                        property,
                        req.target,
                        data.as_bytes(),
                    )
                    .is_ok()
                } else {
                    false
                };
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: req.time,
                    selection: req.selection,
                    target: req.target,
                    requestor: req.requestor,
                    property: if accepted { property } else { NONE },
                };
                let _ = conn.send_event(false, req.requestor, EventMask::NO_EVENT, notify);
                if conn.flush().is_err() {
                    break;
                }
            }
        })?;
    Ok(())
}
