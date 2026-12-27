use super::*;
use crate::{
    agent::quick::{classify, Capture},
    calendar::{full, stamp},
    options,
};
use cpui::{AppControl, Key, Options, Shortcut, Window};
use cpui_desktop::{Event, GlobalShortcuts};

pub(crate) fn quick_window() -> Window {
    Window::named("quick")
}
pub(crate) fn quick_options() -> Options {
    options("Chime · 一行速记")
        .size(500, 144)
        .resizable(false)
        .centered()
        .always_on_top(true)
        .skip_taskbar(true)
}

const BINDING: &str = "mod-shift-space";
const UNAVAILABLE:&str="快捷键未获授权、已占用或当前桌面不支持。可从托盘打开，或将 chime-desktop --quick 绑定到其他按键。";

#[derive(Default)]
pub(crate) struct Quick {
    pub(crate) launch: bool,
    shortcut: Option<Result<GlobalShortcuts, ()>>,
    text: String,
    error: Option<String>,
}
impl Quick {
    fn register(app: &AppControl<'_>) -> Result<GlobalShortcuts, ()> {
        let s = GlobalShortcuts::new("io.github.liyian2.chime").map_err(|_| ())?;
        s.wake_with(app.waker());
        s.register(Shortcut::parse(BINDING).unwrap(), "Chime 一行速记")
            .map_err(|_| ())?;
        Ok(s)
    }

    pub(crate) fn update(&mut self, app: &mut AppControl<'_>, enabled: bool) {
        let mut open = std::mem::take(&mut self.launch);
        if open {
            app.close_window(Window::MAIN);
        }
        if !enabled {
            self.shortcut = None;
        } else if self.shortcut.is_none() {
            self.shortcut = Some(Self::register(app));
        }
        if let Some(Ok(source)) = &self.shortcut {
            for event in source.events() {
                match event {
                    Event::Pressed(_) => open = true,
                    Event::Rejected(_) => self.shortcut = Some(Err(())),
                    _ => {}
                }
            }
        }
        if open {
            app.open_window(quick_window(), quick_options());
            app.focus_window(quick_window());
        }
    }
}

impl Capture<'_> {
    fn preview(&self) -> String {
        match self {
            Self::Reminder { due_ms, .. } => {
                format!("定时提醒   ·   {}   ·   本机时间", full(*due_ms))
            }
            Self::Price {
                code,
                below,
                target,
                ..
            } => format!(
                "盯盘   ·   {code} {} {target}   ·   每日一次",
                if *below { "≤" } else { "≥" }
            ),
            Self::Inbox(_) => "存入待办收件箱   ·   保留原文".into(),
        }
    }
}

impl Chime {
    pub(super) fn quick_settings(&mut self, ui: &mut Ui<'_>, now: i64) {
        let mut enabled = self.desk.data().preferences.quick_shortcut;
        ui.card().w_fill().gap(8).p(15).children(|ui| {
            section(ui, "一行速记");
            let name = if cfg!(target_os = "macos") {
                "全局快捷键   ⌘ ⇧ 空格"
            } else {
                "全局快捷键   Ctrl + Shift + 空格"
            };
            if ui
                .switch(&mut enabled, name)
                .disabled(self.profile.is_demo())
                .changed()
            {
                let result = self.desk.save(now, |w, _| {
                    w.preferences.quick_shortcut = enabled;
                    Ok(())
                });
                self.panel.result(ui, result, "已保存本机快捷键设置");
            }
            if enabled && matches!(self.quick.shortcut, Some(Err(()))) {
                let color = amber(ui);
                ui.text(UNAVAILABLE).text_sm().text_color(color);
            } else {
                ui.text("用面板右上方的加号、托盘或快捷键唤起。未识别的文字保留在待办收件箱中。")
                    .text_sm()
                    .muted();
            }
        });
    }

    pub(crate) fn quick_ui(&mut self, ui: &mut Ui<'_>) {
        let now = now_ms();
        ui.request_repaint_after(Duration::from_millis(
            (MINUTE - now.rem_euclid(MINUTE)) as u64,
        ));
        let mut cancel = ui.key_pressed(Key::Escape);
        let mut save = false;
        ui.column().fill().p(16).gap(10).children(|ui| {
            let input = ui
                .text_input(&mut self.quick.text)
                .autofocus()
                .aria_label("速记内容")
                .placeholder("明天14:00 检查实验 #论文")
                .w_fill()
                .response();
            if input.changed() {
                self.quick.error = None;
            }
            let enter = input.submitted();
            let at = stamp(now, self.desk.device_id());
            let parsed = classify(&self.quick.text, &at);
            let hint = match &self.quick.error {
                Some(err) => err.clone(),
                None if self.quick.text.is_empty() => "也可以输入 510300 <= 3.920 回踩前低".into(),
                None => match &parsed {
                    Ok(c) => c.preview(),
                    Err(e) => e.clone(),
                },
            };
            let theme = ui.theme();
            ui.text(hint)
                .text_sm()
                .text_color(if self.quick.error.is_some() {
                    theme.danger
                } else {
                    theme.muted_foreground
                })
                .truncate();
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text("回车保存   ·   Esc 取消").muted().text_sm();
                ui.spacer();
                cancel |= ui.button("取消").small().ghost().clicked();
                save = ui
                    .button("保存")
                    .small()
                    .primary()
                    .disabled(parsed.is_err())
                    .clicked()
                    || (parsed.is_ok() && enter);
            });
        });
        if save && !cancel {
            let r = self
                .desk
                .save(now, |w, at| classify(&self.quick.text, at)?.save(w, at));
            match r {
                Ok(_) => {
                    cancel = true;
                    ui.waker().wake();
                }
                Err(e) => {
                    self.quick.error = Some(e);
                    ui.request_repaint();
                }
            }
        }
        if cancel {
            self.quick.text.clear();
            self.quick.error = None;
            ui.close_window();
        }
    }
}
