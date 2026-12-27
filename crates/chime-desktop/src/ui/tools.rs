use super::*;
use crate::{
    panel_options,
    tools::{self, Status, Tab},
};
use cpui::{FileDialog, FileDialogOutcome, Window};

const PICKER: &str = "chime-shelf-files";

impl Chime {
    pub(crate) fn receive_shelf_drop(&mut self, ui: &mut Ui<'_>) {
        #[cfg(target_os = "linux")]
        if ui.window() == Window::MAIN {
            if let Some(result) = self.tools.outgoing.poll() {
                self.panel.result(ui, result, "目标应用已接收文件");
            }
        }
        if ui.window() != Window::MAIN && ui.window() != pet() {
            return;
        }
        let paths = match ui.file_dialog_outcome(PICKER) {
            Some(FileDialogOutcome::Chosen(paths)) => paths,
            Some(FileDialogOutcome::Unavailable) => {
                self.panel
                    .error("无法打开文件选择器，请直接拖放文件".into());
                return;
            }
            _ => ui.dropped_files(),
        };
        if paths.is_empty() {
            return;
        }
        let counts = self.tools.shelf.add(paths);
        self.panel.page = Page::Tools;
        self.tools.tab = Tab::Shelf;
        if ui.window() == pet() {
            ui.open_window(Window::MAIN, panel_options());
        }
        let mut message = format!("暂存 {} 项", counts.added);
        if counts.repeated != 0 {
            message += &format!(" · 已有 {} 项", counts.repeated);
        }
        if counts.unavailable != 0 {
            message += &format!(" · 跳过 {} 个目录或失效项", counts.unavailable);
        }
        self.panel.result(ui, Ok(()), &message);
    }

    pub(super) fn tools_ui(&mut self, ui: &mut Ui<'_>) {
        ui.segmented(&mut self.tools.tab).w_fill().children(|tabs| {
            tabs.item(Tab::Shelf, "暂存架").icon(IconName::Folder);
            tabs.item(Tab::Clipboard, "剪贴板")
                .icon(IconName::Clipboard);
        });
        match self.tools.tab {
            Tab::Shelf => self.shelf_ui(ui),
            Tab::Clipboard => {
                self.clipboard_settings(ui);
                self.clipboard_history(ui);
            }
        }
    }

    fn shelf_ui(&mut self, ui: &mut Ui<'_>) {
        let shelf = &mut self.tools.shelf;
        let count = shelf.entries.len();
        let selected = shelf.selected();
        ui.card().w_fill().p(14).gap(9).children(|ui| {
            ui.row().items_center().gap(8).w_fill().children(|ui| {
                section(ui, &format!("暂存文件  ·  {count}"));
                ui.spacer();
                if ui
                    .button("选取文件")
                    .icon(IconName::Plus)
                    .outline()
                    .small()
                    .clicked()
                {
                    ui.show_file_dialog(
                        PICKER,
                        FileDialog::open_files().title("将文件添加到暂存架"),
                    );
                }
                if count > 0 && icon_button(ui, "清空暂存架", IconName::Trash) {
                    shelf.entries.clear();
                    ui.request_repaint();
                }
            });
            ui.text("可从多个目录分批拖到桌宠或主面板。移除只清掉本机引用。")
                .text_sm()
                .muted();
            if shelf.entries.is_empty() {
                return;
            }
            #[cfg(target_os = "linux")]
            let wayland = tools::xdnd::Release::wayland(ui);
            #[cfg(not(target_os = "linux"))]
            let wayland = false;
            if wayland {
                ui.text("此 Wayland 窗口可用文件复制或打开原目录。")
                    .text_sm()
                    .muted();
            }
            ui.row().items_center().gap(6).w_fill().children(|ui| {
                let scope = if selected > 0 {
                    format!("所选 {selected} 项")
                } else {
                    format!("全部 {count} 项")
                };
                #[cfg(any(target_os = "macos", target_os = "linux", windows))]
                if !wayland {
                    let handle = ui
                        .button(format!("拖出{scope}"))
                        .icon(IconName::GripVertical)
                        .primary()
                        .small()
                        .response();
                    if handle.clicked() {
                        self.panel.result(ui, Ok(()), "按住此按钮拖到目标应用");
                    }
                    #[cfg(target_os = "linux")]
                    {
                        struct Batch(Vec<std::path::PathBuf>);
                        if ui.drag_source(&handle, || Batch(shelf.batch())) {
                            ui.set_cursor(CursorIcon::Grabbing);
                            ui.drag_preview(|ui| {
                                ui.text(format!("拖出{scope}")).text_sm();
                            });
                        }
                        if let Some(Batch(paths)) = ui.take_dropped_outside::<Batch>() {
                            if ui.input().released && ui.window_focused() {
                                let result = tools::xdnd::Release::from_ui(ui)
                                    .ok_or_else(|| {
                                        String::from("当前窗口无法拖出，请复制文件后粘贴")
                                    })
                                    .and_then(|at| {
                                        self.tools.outgoing.start(at, paths, ui.waker())
                                    });
                                self.panel.result(ui, result, "已请求目标应用接收文件");
                            }
                        }
                    }
                    #[cfg(any(target_os = "macos", windows))]
                    {
                        let mut missing = false;
                        ui.drag_out(&handle, || {
                            let mut paths = shelf.batch();
                            if paths.iter().any(|path| !path.is_file()) {
                                missing = true;
                                paths.clear();
                            }
                            cpui::DragOut::files(paths)
                        });
                        if missing {
                            self.panel.error("有原文件已不可用，请重新选取".into());
                        }
                    }
                }
                #[cfg(target_os = "linux")]
                if ui
                    .button(format!("复制{scope}"))
                    .icon(IconName::Copy)
                    .outline()
                    .small()
                    .clicked()
                {
                    let paths = shelf.batch();
                    let result = if paths.iter().all(|p| p.is_file()) {
                        tools::copy_files(&paths)
                    } else {
                        Err("有原文件已不可用，请重新选取".into())
                    };
                    self.panel
                        .result(ui, result, "已复制文件列表，可粘贴到文件管理器");
                }
                if ui.button("复制路径").outline().small().clicked() {
                    let paths = shelf.batch();
                    if paths
                        .iter()
                        .any(|p| p.to_str().is_none_or(|s| s.contains(['\n', '\r'])))
                    {
                        self.panel
                            .error("文件名含特殊字符，无法按行复制路径".into());
                    } else {
                        let text = paths
                            .iter()
                            .filter_map(|p| p.to_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        let result = tools::copy_text(ui, &text);
                        self.panel.result(ui, result, "已复制路径");
                    }
                }
                ui.spacer();
                if selected > 0 && ui.button("移除所选").ghost().small().clicked() {
                    shelf.remove_selected();
                    ui.request_repaint();
                }
            });
        });

        let mut remove = None;
        for (index, file) in shelf.entries.iter_mut().enumerate() {
            let name = file.path.file_name().unwrap_or_default().to_string_lossy();
            let directory = file.path.parent().unwrap_or(&file.path);
            let label = directory
                .file_name()
                .unwrap_or(directory.as_os_str())
                .to_string_lossy();
            ui.key(&file.path, |ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    if ui
                        .checkbox(&mut file.selected, "")
                        .aria_label(format!("选择 {name}"))
                        .changed()
                    {
                        ui.request_repaint();
                    }
                    ui.column().gap(2).w_fill().children(|ui| {
                        ui.text(&name)
                            .font_medium()
                            .w_fill()
                            .truncate()
                            .tooltip(file.path.display());
                        ui.text(format!("{label}  ·  {}", directory.display()))
                            .muted()
                            .text_sm()
                            .w_fill()
                            .truncate()
                            .tooltip(directory.display());
                    });
                    if icon_button(ui, "打开原目录", IconName::Folder) {
                        self.panel
                            .result(ui, tools::show_parent(&file.path), "已请求打开原目录");
                    }
                    if icon_button(ui, "移出暂存架", IconName::Close) {
                        remove = Some(index);
                    }
                });
            });
        }
        if let Some(index) = remove {
            shelf.entries.remove(index);
            ui.request_repaint();
        }
    }

    fn clipboard_history(&mut self, ui: &mut Ui<'_>) {
        let session = self.tools.clipboard.session();
        if session.status != Status::Watching {
            return;
        }
        ui.text_input(&mut self.tools.search)
            .aria_label("搜索预览")
            .placeholder("只搜索打码后的预览")
            .w_fill();
        let mut items = session.history.find(&self.tools.search).peekable();
        if items.peek().is_none() {
            ui.text(if self.tools.search.is_empty() {
                "复制文本后会显示在这里。只有点击「复制原文」才会取出完整内容。"
            } else {
                "没有匹配的预览"
            })
            .text_sm()
            .muted();
        }
        for item in items {
            ui.key(item.id, |ui| {
                ui.row().w_fill().items_center().gap(7).children(|ui| {
                    let copied = chrono::DateTime::<chrono::Local>::from(item.copied);
                    ui.text(copied.format("%H:%M:%S")).text_sm().muted();
                    ui.text(item.preview()).truncate().w_fill();
                    if let Some(code) = item.code() {
                        if ui.button("填入价位").small().outline().clicked() {
                            match self.panel.watch.draft_for_code(code) {
                                Ok(()) => {
                                    self.panel.page = Page::Market;
                                    self.panel.brief = None;
                                    ui.request_repaint();
                                }
                                Err(e) => self.panel.error(e),
                            }
                        }
                    }
                    if ui.button("复制原文").small().ghost().clicked() {
                        if let Some(original) = session.history.original(item.id) {
                            let result = tools::copy_text(ui, original);
                            self.panel.result(ui, result, "已复制原文");
                        }
                    }
                });
            });
        }
    }

    pub(super) fn clipboard_settings(&mut self, ui: &mut Ui<'_>) {
        let status = self.tools.clipboard.session().status;
        let mut watching = matches!(status, Status::Connecting | Status::Watching);
        ui.card().w_fill().p(14).gap(8).children(|ui| {
            ui.row().items_center().gap(8).w_fill().children(|ui| {
                if ui
                    .switch(&mut watching, "记录复制的文本")
                    .disabled(!cfg!(any(target_os = "macos", target_os = "linux")))
                    .changed()
                {
                    self.tools.search.clear();
                    if watching {
                        self.tools.clipboard.start(ui.waker());
                    } else {
                        self.tools.clipboard.pause();
                    }
                    ui.request_repaint();
                }
                ui.spacer();
                if watching && ui.button("清空历史").small().outline().clicked() {
                    self.tools.search.clear();
                    self.tools.clipboard.start(ui.waker());
                    ui.request_repaint();
                }
            });
            let hint = if !cfg!(any(target_os = "macos", target_os = "linux")) {
                "此平台暂不支持隐私剪贴板"
            } else {
                match status {
                    Status::Off => "默认关闭。开启后仅记录本次运行中新复制的文本，暂停即清空。",
                    Status::Connecting => "正在连接本机剪贴板…",
                    Status::Watching => {
                        "仅本机内存 · 最多 30 条 · 普通文本 10 分钟 · 打码文本 1 分钟"
                    }
                    Status::Unavailable => "本机剪贴板不可用，已停止记录。请检查权限或 X11 连接。",
                }
            };
            ui.text(hint).text_sm().muted();
            ui.text("跳过带隐藏标记的内容。打码为启发式判断，如需复制密码，建议先暂停。")
                .text_sm()
                .muted();
        });
    }
}
