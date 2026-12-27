use super::*;
use crate::bookmarks::{Bookmark, Bookmarks, Launch, Viewer, DEFAULT_VERRE_PORT};
use cpui::{FileDialog, FileDialogOutcome};
use std::path::Path;

struct Editor {
    task: String,
    target: String,
    page: String,
}

pub(crate) struct View {
    store: Result<Bookmarks, String>,
    draft: Option<Editor>,
    revision: Option<usize>,
    pub(crate) launch: fn(&Launch) -> Result<(), String>,
}
impl View {
    pub(crate) fn new(dir: &Path) -> Self {
        Self {
            store: Bookmarks::load(dir),
            draft: None,
            revision: None,
            launch: Launch::start,
        }
    }
    pub(crate) fn reconcile(&mut self, w: &crate::workspace::Workspace) -> Result<(), String> {
        let revision = w.journal.len();
        if self.revision == Some(revision) {
            return Ok(());
        }
        self.revision = Some(revision);
        if self
            .draft
            .as_ref()
            .is_some_and(|d| w.tasks.get(&d.task).is_none())
        {
            self.draft = None;
        }
        if let Ok(store) = &mut self.store {
            store.forget_deleted(&w.tasks)?;
        }
        Ok(())
    }
    pub(super) fn has(&self, id: &str) -> bool {
        self.store.as_ref().is_ok_and(|b| b.get(id).is_some())
    }
    fn open(&self, id: &str, port: u16) -> Result<String, String> {
        let bookmark = self
            .store
            .as_ref()
            .map_err(Clone::clone)?
            .get(id)
            .ok_or("书签已移除")?;
        let destination = bookmark.destination(port)?;
        let viewer = bookmark.page.and_then(|_| Viewer::installed());
        let request = destination.plan(viewer)?;
        (self.launch)(&request)?;
        Ok(request.message)
    }
}

fn label(b: &Bookmark) -> String {
    let target = b.target.as_str();
    if let Some(n) = b.page {
        return format!("本机 PDF  ·  第 {n} 页");
    }
    if Path::new(target).is_absolute() {
        return Path::new(target)
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or("本机文件或目录")
            .to_owned();
    }
    if target.contains("://") {
        return target
            .parse::<http::Uri>()
            .ok()
            .and_then(|v| v.host().map(str::to_owned))
            .unwrap_or_else(|| "网页".into());
    }
    if target
        .get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case("arxiv:"))
        || !target.contains(':')
    {
        return target.into();
    }
    "Verre 会话".into()
}

impl Chime {
    pub(super) fn open_bookmark(&mut self, ui: &mut Ui<'_>, id: &str) {
        let port = self.verre.online_port().unwrap_or(DEFAULT_VERRE_PORT);
        match self.bookmarks.open(id, port) {
            Ok(message) => {
                self.panel.result(ui, Ok(()), &message);
            }
            Err(e) => self.panel.error(e),
        }
    }

    pub(super) fn bookmark_row(&mut self, ui: &mut Ui<'_>, id: &str) {
        let store = match &mut self.bookmarks.store {
            Ok(store) => store,
            Err(message) => {
                ui.text(message.as_str()).muted().text_sm();
                return;
            }
        };
        let current = store.get(id);
        let Some(draft) = self.bookmarks.draft.as_mut().filter(|d| d.task == id) else {
            let mut launch = false;
            ui.row().items_center().w_fill().gap(8).children(|ui| {
                if let Some(b) = current {
                    let color = ui.theme().accent;
                    ui.icon(IconName::Bookmark).size(15).text_color(color);
                    ui.text(label(b)).w_fill().text_sm().truncate();
                    launch = ui.button("接着干").outline().small().clicked();
                } else {
                    ui.text("本机书签").muted().text_sm();
                    ui.spacer();
                }
                if ui
                    .button(if current.is_some() {
                        "修改书签"
                    } else {
                        "添加书签"
                    })
                    .small()
                    .ghost()
                    .icon(IconName::Bookmark)
                    .clicked()
                {
                    self.bookmarks.draft = Some(Editor {
                        task: id.into(),
                        target: current.map(|b| b.target.clone()).unwrap_or_default(),
                        page: current
                            .and_then(|b| b.page)
                            .map(|n| n.to_string())
                            .unwrap_or_default(),
                    });
                    ui.request_repaint();
                }
            });
            if launch {
                self.open_bookmark(ui, id);
            }
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let mut remove = false;
        let key = ("bookmark", id);
        ui.card().w_fill().gap(9).p(12).children(|ui| {
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                section(ui, "本机书签");
                ui.spacer();
                if ui.button("选文件").small().outline().clicked() {
                    ui.show_file_dialog(key, FileDialog::open_file());
                }
                if ui.button("选目录").small().outline().clicked() {
                    ui.show_file_dialog(key, FileDialog::open_folder());
                }
            });
            match ui.file_dialog_outcome(key) {
                Some(FileDialogOutcome::Chosen(paths)) => {
                    if let Some(s) = paths.first().and_then(|p| p.to_str()) {
                        draft.target = s.to_owned();
                        draft.page.clear();
                    } else {
                        self.panel.error("文件路径无法显示，请选择其他文件".into())
                    }
                }
                Some(FileDialogOutcome::Unavailable) => {
                    self.panel.error("无法打开选择器，请填写绝对路径".into())
                }
                _ => {}
            }
            submit = ui
                .text_input(&mut draft.target)
                .aria_label("书签地址")
                .w_fill()
                .placeholder("绝对路径、网址、arXiv:2401.12345 或 verre:codex:…")
                .autofocus()
                .submitted();
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text("PDF 页码").text_sm();
                submit |= ui
                    .text_input(&mut draft.page)
                    .w(80)
                    .placeholder("可选")
                    .aria_label("PDF 页码")
                    .submitted();
                ui.spacer();
                ui.text("仅此电脑可见").muted().text_sm();
            });
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if current.is_some() {
                    remove = ui.button("移除书签").ghost().small().clicked();
                }
                ui.spacer();
                cancel = ui.button("取消").ghost().small().clicked();
                submit |= ui.button("保存书签").primary().small().clicked();
            });
        });
        if cancel {
            self.bookmarks.draft = None;
            ui.request_repaint();
        } else if remove || submit {
            let (result, message) = if remove {
                (store.clear(id), "已移除本机书签")
            } else {
                (store.set(id, &draft.target, &draft.page), "已保存本机书签")
            };
            if self.panel.result(ui, result, message).is_some() {
                self.bookmarks.draft = None;
            }
        }
    }
}
