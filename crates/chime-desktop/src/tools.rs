//! Session-only tools. Deliberately outside Desk, Workspace and the command API.
mod history;
#[cfg(target_os = "macos")]
mod macos;
mod monitor;
mod shelf;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub(crate) mod xdnd;

pub(crate) use monitor::Status;
#[cfg(target_os = "linux")]
pub(crate) use x11::copy_files;

#[derive(Default, Clone, Copy, Hash, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Shelf,
    Clipboard,
}

#[derive(Default)]
pub(crate) struct Tools {
    #[cfg(target_os = "linux")]
    pub outgoing: xdnd::Outbound,
    pub tab: Tab,
    pub shelf: shelf::Shelf,
    pub clipboard: monitor::Clipboard,
    pub search: String,
}

pub(crate) fn copy_text(ui: &mut cpui::Ui<'_>, text: &str) -> Result<(), String> {
    if cfg!(test) {
        // In-memory FrameOutput only. No native application loop in tests.
        ui.copy_text(text);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        macos::copy_text(text)
    }
    #[cfg(target_os = "linux")]
    {
        x11::copy_text(text)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        ui.copy_text(text);
        Ok(())
    }
}

/// Open only the containing directory. Never execute a user-supplied file.
pub(crate) fn show_parent(path: &std::path::Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let directory = path
        .parent()
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or("原目录已不可用")?;
    let program = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else if cfg!(windows) {
        "explorer.exe"
    } else {
        "/usr/bin/xdg-open"
    };
    let mut child = Command::new(program)
        .arg(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法打开原目录")?;
    let _ = std::thread::Builder::new()
        .name("shelf-folder".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}
