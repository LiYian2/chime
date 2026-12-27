//! Xdnd on X11 and XWayland windows. CPUI tracks the entire gesture. Only
//! after an explicit outside release do we open a short-lived X connection.
//! No global input hook or grab, and no access to CLIPBOARD or PRIMARY.
use super::shelf::file_lists;
use cpui::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    Ui, Waker,
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, Event},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
    COPY_DEPTH_FROM_PARENT, NONE,
};

#[cfg(test)]
mod tests;

const FAILED: &str = "目标未确认接收。请检查目标应用，也可复制文件后粘贴";
type XResult<T> = Result<T, Box<dyn std::error::Error>>;

pub(crate) struct Release {
    window: Window,
    x: i16,
    y: i16,
}

impl Release {
    pub fn wayland(ui: &Ui<'_>) -> bool {
        matches!(
            ui.window_handle().map(|h| h.as_raw()),
            Ok(RawWindowHandle::Wayland(_))
        )
    }

    pub fn from_ui(ui: &Ui<'_>) -> Option<Self> {
        let window = match ui.window_handle().ok()?.as_raw() {
            RawWindowHandle::Xlib(h) => Window::try_from(h.window).ok()?,
            RawWindowHandle::Xcb(h) => h.window.get(),
            _ => return None,
        };
        let coord = |p: f32| {
            let v = (p * ui.scale_factor()).round();
            (i16::MIN as f32..=i16::MAX as f32)
                .contains(&v)
                .then_some(v as i16)
        };
        let (x, y) = ui.pointer()?;
        Some(Self {
            window,
            x: coord(x)?,
            y: coord(y)?,
        })
    }
}

#[derive(Default)]
pub(crate) struct Outbound(Option<Receiver<Result<(), String>>>);
impl Outbound {
    pub fn start(&mut self, at: Release, paths: Vec<PathBuf>, wake: Waker) -> Result<(), String> {
        if self.0.is_some() {
            return Err("请稍候，正在等待上次拖放完成".into());
        }
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("chime-file-drop".into())
            .spawn(move || {
                let result = if paths.iter().any(|p| !p.is_file()) {
                    Err("有原文件不可用，请重新选取".into())
                } else if let Some((list, _)) = file_lists(&paths) {
                    match transfer(at, &list) {
                        Ok(Outcome::Copied) => Ok(()),
                        Ok(Outcome::TimedOut) => {
                            Err("接收超时。请先检查目标应用，避免重复添加".into())
                        }
                        Ok(Outcome::Refused) => {
                            Err("目标不支持拖放复制，请尝试复制文件后粘贴".into())
                        }
                        Err(_) => Err(FAILED.into()),
                    }
                } else {
                    Err("文件列表过长，请分批拖出".into())
                };
                if tx.send(result).is_ok() {
                    wake.wake();
                }
            })
            .map_err(|_| "无法拖出，请复制文件后粘贴")?;
        self.0 = Some(rx);
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<(), String>> {
        let result = match self.0.as_ref()?.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(FAILED.into()),
        };
        self.0 = None;
        Some(result)
    }
}

x11rb::atom_manager! {
    Atoms:Cookies{
        XdndAware,XdndActionList,XdndActionCopy,XdndSelection,XdndEnter,
        XdndPosition,XdndStatus,XdndLeave,XdndDrop,XdndFinished,
        TARGETS,URI:b"text/uri-list",
    }
}

enum Outcome {
    Copied,
    Refused,
    TimedOut,
}

fn transfer(at: Release, urls: &str) -> XResult<Outcome> {
    let (conn, screen) = RustConnection::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let a = Atoms::new(&conn)?.reply()?;
    let location = conn
        .translate_coordinates(at.window, root, at.x, at.y)?
        .reply()?;
    if !location.same_screen {
        return Err("different screens".into());
    }

    // The first child of the root may be a window manager's decoration.
    let (x, y) = (location.dst_x, location.dst_y);
    let mut target = location.child;
    let mut version = 0;
    for _ in 0..24 {
        if target == NONE || target == at.window {
            return Ok(Outcome::Refused);
        }
        let aware = conn
            .get_property(false, target, a.XdndAware, AtomEnum::ATOM, 0, 1)?
            .reply()?;
        if let Some(v) = aware.value32().and_then(|mut xs| xs.next()) {
            version = v.min(5);
            break;
        }
        target = conn
            .translate_coordinates(root, target, x, y)?
            .reply()?
            .child;
    }
    if version < 3 {
        return Ok(Outcome::Refused);
    }
    let source = conn.generate_id()?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        source,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )?
    .check()?;
    // Request a server timestamp. Do not substitute the host's wall clock.
    conn.change_property32(
        PropMode::REPLACE,
        source,
        a.XdndActionList,
        AtomEnum::ATOM,
        &[a.XdndActionCopy],
    )?
    .check()?;
    let Some(Event::PropertyNotify(event)) = conn.poll_for_event()? else {
        return Err("missing server time".into());
    };
    let time = event.time;
    conn.set_selection_owner(source, a.XdndSelection, time)?
        .check()?;
    if conn.get_selection_owner(a.XdndSelection)?.reply()?.owner != source {
        return Err("failed to own Xdnd selection".into());
    }
    let send = |kind: Atom, b: u32, c: u32, d: u32, e: u32| -> XResult<()> {
        let event = ClientMessageEvent::new(32, target, kind, [source, b, c, d, e]);
        conn.send_event(false, target, EventMask::NO_EVENT, event)?;
        conn.flush()?;
        Ok(())
    };
    send(a.XdndEnter, version << 24, a.URI, NONE, NONE)?;
    let position = (u32::from(x as u16) << 16) | u32::from(y as u16);
    send(a.XdndPosition, 0, position, time, a.XdndActionCopy)?;
    let mut dropped = false;
    let mut sent = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        match conn.poll_for_event()? {
            Some(Event::ClientMessage(e)) if e.format == 32 && e.window == source => {
                let data = e.data.as_data32();
                if data[0] != target {
                    continue;
                }
                if e.type_ == a.XdndStatus && !dropped {
                    if data[1] & 1 == 0 || data[4] != a.XdndActionCopy {
                        break;
                    }
                    send(a.XdndDrop, 0, time, 0, 0)?;
                    dropped = true;
                } else if e.type_ == a.XdndFinished && dropped {
                    if sent && (version < 5 || data[1] & 1 != 0 && data[2] == a.XdndActionCopy) {
                        return Ok(Outcome::Copied);
                    }
                    break;
                }
            }
            Some(Event::SelectionRequest(req))
                if req.response_type == SELECTION_REQUEST_EVENT
                    && req.owner == source
                    && req.selection == a.XdndSelection =>
            {
                // Toolkits can use a helper window on their own X connection.
                let same_client = (req.requestor ^ target) & !conn.setup().resource_id_mask == 0;
                let mut property = if req.property == NONE {
                    req.target
                } else {
                    req.property
                };
                // Do not reveal even filenames on hover or a rejected move.
                if dropped && same_client && req.target == a.URI {
                    conn.change_property8(
                        PropMode::REPLACE,
                        req.requestor,
                        property,
                        a.URI,
                        urls.as_bytes(),
                    )?
                    .check()?;
                    sent = true;
                } else if same_client && req.target == a.TARGETS {
                    conn.change_property32(
                        PropMode::REPLACE,
                        req.requestor,
                        property,
                        AtomEnum::ATOM,
                        &[a.TARGETS, a.URI],
                    )?
                    .check()?;
                } else {
                    property = NONE
                }
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: req.time,
                    requestor: req.requestor,
                    selection: req.selection,
                    target: req.target,
                    property,
                };
                conn.send_event(false, req.requestor, EventMask::NO_EVENT, notify)?;
                conn.flush()?;
            }
            Some(Event::SelectionClear(_) | Event::Error(_)) => break,
            None => thread::sleep(Duration::from_millis(5)),
            _ => {}
        }
    }
    if !dropped {
        send(a.XdndLeave, 0, 0, 0, 0)?;
    }
    if Instant::now() >= deadline {
        Ok(Outcome::TimedOut)
    } else if !dropped {
        Ok(Outcome::Refused)
    } else {
        Err("drop not confirmed".into())
    }
}
