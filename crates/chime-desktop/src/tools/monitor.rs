use super::history::History;
use std::{
    sync::{mpsc, Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Status {
    #[default]
    Off,
    Connecting,
    Watching,
    Unavailable,
}

#[derive(Default)]
pub(crate) struct Session {
    pub status: Status,
    pub history: History,
}

#[derive(Default)]
pub(crate) struct Clipboard {
    session: Arc<Mutex<Session>>,
    stop: Option<mpsc::Sender<()>>,
}

impl Clipboard {
    pub fn start(&mut self, waker: cpui::Waker) {
        if cfg!(test) {
            // Offscreen tests can exercise switches and Clear without native clipboard I/O.
            self.pause();
            self.session().status = Status::Watching;
            return;
        }
        #[cfg(target_os = "macos")]
        self.start_with(waker, super::macos::open);
        #[cfg(target_os = "linux")]
        self.start_with(waker, super::x11::open);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        self.start_with(waker, || Err::<fn() -> Result<Option<String>, ()>, _>(()));
    }

    pub fn session(&self) -> MutexGuard<'_, Session> {
        let mut session = self.session.lock().unwrap_or_else(|p| p.into_inner());
        session.history.expire(SystemTime::now());
        session
    }

    pub fn pause(&mut self) {
        // A new session isolates late reads, including a read racing with Clear.
        self.stop = None;
        self.session = Arc::default();
    }

    fn start_with<F, R>(&mut self, waker: cpui::Waker, open: F)
    where
        F: FnOnce() -> Result<R, ()> + Send + 'static,
        R: FnMut() -> Result<Option<String>, ()>,
    {
        self.pause();
        self.session().status = Status::Connecting;
        let (stop, cancelled) = mpsc::channel();
        let session = Arc::downgrade(&self.session);
        let worker = std::thread::Builder::new()
            .name("clipboard-history".into())
            .spawn(move || {
                let publish = |status, text| {
                    if let Some(shared) = session.upgrade() {
                        let mut state = shared.lock().unwrap_or_else(|p| p.into_inner());
                        let now = SystemTime::now();
                        let mut changed = state.status != status;
                        state.status = status;
                        changed |= state.history.expire(now);
                        if let Some(text) = text {
                            changed |= state.history.record(now, text);
                        }
                        if status == Status::Unavailable {
                            state.history = History::default();
                        }
                        drop(state);
                        if changed {
                            waker.wake();
                        }
                    }
                };
                if session.strong_count() == 0 {
                    return;
                }
                let Ok(mut read) = open() else {
                    publish(Status::Unavailable, None);
                    return;
                };
                publish(Status::Watching, None);
                // Wait on disconnection, not a UI timer. Never hold the lock across
                // clipboard I/O, and only redraw on a state or content change.
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    cancelled.recv_timeout(Duration::from_millis(750))
                {
                    match read() {
                        Ok(text) => publish(Status::Watching, text),
                        Err(()) => {
                            publish(Status::Unavailable, None);
                            return;
                        }
                    }
                }
            });
        if worker.is_ok() {
            self.stop = Some(stop);
        } else {
            self.session().status = Status::Unavailable;
        }
    }
}

#[cfg(any(test, target_os = "macos"))]
pub(super) fn changed_only<C: Fn() -> isize, R: Fn() -> Option<String>>(
    generation: C,
    read: R,
) -> impl FnMut() -> Result<Option<String>, ()> {
    let mut previous = generation();
    move || {
        let current = generation();
        if current == previous {
            return Ok(None);
        }
        previous = current;
        let text = read();
        Ok(if generation() == current { text } else { None })
    }
}

#[cfg(any(test, target_os = "linux"))]
pub(super) fn private_owner(class: &[u8]) -> bool {
    let name = String::from_utf8_lossy(class).to_ascii_lowercase();
    [
        "password",
        "keepass",
        "bitwarden",
        "lastpass",
        "enpass",
        "protonpass",
        "proton.pass",
        "dashlane",
        "kwallet",
        "passbolt",
        "secrets",
        "gopass",
        "passman",
        "roboform",
        "nordpass",
        "safeincloud",
        "strongbox",
    ]
    .iter()
    .any(|hint| name.contains(hint))
}

/// Only request plain text after checking every advertised format. External
/// owners can invent new password/hidden markers, so unknown formats fail closed.
/// In particular, skip source-marked data rather than reading source metadata.
#[cfg(any(test, target_os = "macos", target_os = "linux"))]
pub(super) fn read_public<'a>(
    formats: impl IntoIterator<Item = &'a str>,
    read: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let mut plain = false;
    for format in formats {
        match format.to_ascii_lowercase().as_str() {
            "public.utf8-plain-text"
            | "utf8_string"
            | "text/plain;charset=utf-8"
            | "text/plain;charset=utf8"
            | "text/plain" => plain = true,
            "nsstringpboardtype"
            | "public.utf16-plain-text"
            | "public.utf16-external-plain-text"
            | "public.traditional-mac-plain-text"
            | "public.html"
            | "public.rtf"
            | "nshtmlpboardtype"
            | "nsrtfpboardtype"
            | "org.chromium.web-custom-data"
            | "org.chromium.source-url"
            | "targets"
            | "multiple"
            | "timestamp"
            | "save_targets"
            | "compound_text"
            | "string"
            | "text"
            | "text/html"
            | "text/rtf"
            | "text/richtext" => {}
            _ => return None,
        }
    }
    if plain {
        read()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_known_password_managers_even_if_their_owner_only_offers_utf8() {
        for class in [
            b"keepassxc\0KeePassXC\0".as_slice(),
            b"1Password",
            b"Bitwarden",
            b"org.gnome.World.Secrets",
        ] {
            assert!(private_owner(class));
        }
        assert!(!private_owner(b"org.gnome.TextEditor"));
    }

    #[test]
    fn skip_startup_contents_and_discard_changed_owners() {
        let generation = std::cell::Cell::new(8);
        let mut poll = changed_only(
            || generation.get(),
            || match generation.get() {
                8 => panic!("must not read a pre-existing copy"),
                9 => Some("fresh".into()),
                _ => {
                    generation.set(11);
                    Some("stale".into())
                }
            },
        );
        assert!(poll().unwrap().is_none());
        generation.set(9);
        assert_eq!(poll().unwrap().as_deref(), Some("fresh"));
        assert!(poll().unwrap().is_none());
        generation.set(10);
        assert!(poll().unwrap().is_none());
    }

    #[test]
    fn monitoring_is_opt_in_and_pausing_discards_in_flight_reads() {
        let mut clipboard = Clipboard::default();
        assert_eq!(clipboard.session().status, Status::Off);
        let (send, receive) = std::sync::mpsc::channel();
        let (refresh, frames) = std::sync::mpsc::channel();
        let waker = cpui::Waker::new(move || {
            let _ = refresh.send(());
        });
        clipboard.start_with(waker, || {
            Ok(move || receive.recv().map(Some).map_err(|_| ()))
        });
        let next_frame = || frames.recv_timeout(Duration::from_secs(3)).unwrap();
        next_frame();
        assert_eq!(clipboard.session().status, Status::Watching);
        send.send("ETF 510300".to_owned()).unwrap();
        next_frame();
        assert_eq!(clipboard.session().history.find("").count(), 1);
        clipboard.pause();
        let _ = send.send("不得进入历史".to_owned());
        assert_eq!(clipboard.session().status, Status::Off);
        assert_eq!(clipboard.session().history.find("").count(), 0);
    }

    #[test]
    fn hidden_sources_are_rejected_before_asking_for_the_payload() {
        for marker in [
            "org.nspasteboard.ConcealedType",
            "org.nspasteboard.TransientType",
            "org.nspasteboard.AutoGeneratedType",
            "com.agilebits.onepassword",
            "com.apple.is-remote-clipboard",
            "x-kde-passwordManagerHint",
            "application/x-keepassxc",
            "text/uri-list",
            "x-special/gnome-copied-files",
            "public.file-url",
            "public.url",
            "application/x-kde-cutselection",
            "org.nspasteboard.source",
        ] {
            assert!(read_public(["UTF8_STRING", marker], || panic!("unexpected read")).is_none());
        }
        assert_eq!(
            read_public(["public.utf8-plain-text"], || Some("论文".into())).as_deref(),
            Some("论文")
        );
    }
}
