use super::Destination;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use std::path::Path;

const FILE_URL: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[derive(Clone, Copy)]
pub enum Viewer {
    Chromium(&'static str),
    Gnome(&'static str),
}

impl Viewer {
    pub fn installed() -> Option<Self> {
        let viewers: &[Self] = if cfg!(target_os = "macos") {
            &[
                Self::Chromium("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
                Self::Chromium("/Applications/Chromium.app/Contents/MacOS/Chromium"),
            ]
        } else if cfg!(target_os = "linux") {
            &[
                Self::Gnome("/usr/bin/papers"),
                Self::Gnome("/usr/bin/evince"),
            ]
        } else {
            &[]
        };
        viewers.iter().copied().find(|v| match v {
            Self::Chromium(p) | Self::Gnome(p) => Path::new(p).is_file(),
        })
    }
}

pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub message: String,
}

impl Destination {
    pub fn plan(&self, viewer: Option<Viewer>) -> Result<Launch, String> {
        let mut launch = Launch {
            program: if cfg!(target_os = "macos") {
                "/usr/bin/open".to_owned()
            } else if cfg!(windows) {
                std::env::var("SystemRoot").map_err(|_| "系统文件管理器不可用")? + r"\explorer.exe"
            } else {
                "/usr/bin/xdg-open".to_owned()
            },
            args: vec![],
            message: "已请求打开书签".into(),
        };
        match self {
            Self::Web(url) => launch.args.push(url.clone()),
            Self::Local { path, page } => {
                let file = path.to_str().ok_or("文件路径无法表示为文字")?;
                if let Some(n) = page {
                    launch.message = format!("已请求打开 PDF 第 {n} 页");
                    match viewer {
                        Some(Viewer::Chromium(browser)) => {
                            launch.program = browser.into();
                            launch.args.push(format!(
                                "file://{}#page={n}",
                                utf8_percent_encode(file, FILE_URL)
                            ));
                            return Ok(launch);
                        }
                        Some(Viewer::Gnome(reader)) => {
                            launch.program = reader.into();
                            launch.args.push(format!("--page-index={n}"));
                        }
                        None => launch.message = format!("使用默认阅读器，请手动跳到第 {n} 页"),
                    }
                }
                launch.args.push(file.into());
            }
        }
        Ok(launch)
    }
}

impl Launch {
    pub fn start(&self) -> Result<(), String> {
        use std::process::{Command, Stdio};
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "无法打开书签，请检查默认应用或阅读器")?;
        let _ = std::thread::Builder::new()
            .name("chime-bookmark".into())
            .spawn(move || {
                let _ = child.wait();
            });
        Ok(())
    }
}
