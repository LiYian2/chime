mod alarms;
mod audit;
pub(crate) mod bookmarks;
pub(crate) mod brief;
#[cfg(unix)]
mod codex;
mod journal;
pub(crate) mod quick;
mod settings;
mod sync;
mod tasks;
mod tools;
mod verre;
mod watch;

use crate::{
    calendar::{heading, now_ms, short, Moment, MINUTE},
    pet, Chime,
};
use cpui::{Color, CursorIcon, Date, IconName, Response, Theme, Ui};
use std::time::Duration;

pub(crate) fn light() -> Theme {
    let mut theme = Theme::light()
        .with_accent(Color::hex(0x17695c))
        .with_font_size(14)
        .with_radius(9);
    theme.background = Color::hex(0xf7f9f7);
    theme.foreground = Color::hex(0x183731);
    theme.muted = Color::hex(0xeaf0ed);
    theme.muted_foreground = Color::hex(0x5e706a);
    theme.border = Color::hex(0xdce5df);
    theme
}
pub(crate) fn dark() -> Theme {
    let mut theme = Theme::dark()
        .with_accent(Color::hex(0x8cdac1))
        .with_font_size(14)
        .with_radius(9);
    theme.background = Color::hex(0x131d1b);
    theme.foreground = Color::hex(0xebf4ef);
    theme.surface = Color::hex(0x1d2a27);
    theme.muted = Color::hex(0x263733);
    theme.border = Color::hex(0x364842);
    theme.muted_foreground = Color::hex(0xa2b6ae);
    theme
}
fn mint(ui: &Ui<'_>) -> Color {
    if ui.theme().is_dark() {
        Color::hex(0x1f4037)
    } else {
        Color::hex(0xe1f2e9)
    }
}
fn warm(ui: &Ui<'_>) -> Color {
    if ui.theme().is_dark() {
        Color::hex(0x482f1a)
    } else {
        Color::hex(0xffeed5)
    }
}
fn amber(ui: &Ui<'_>) -> Color {
    if ui.theme().is_dark() {
        Color::hex(0xffc28a)
    } else {
        Color::hex(0x904814)
    }
}
fn clicked(ui: &mut Ui<'_>, response: Response) -> bool {
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer)
    }
    response.clicked()
}
fn icon_button(ui: &mut Ui<'_>, label: &str, icon: IconName) -> bool {
    ui.button(label)
        .icon(icon)
        .small()
        .ghost()
        .icon_only()
        .tooltip(label)
        .clicked()
}
fn section(ui: &mut Ui<'_>, text: &str) {
    ui.text(text).text_size(15).font_semibold();
}
fn date_time(ui: &mut Ui<'_>, at: &mut Moment) {
    let compact = ui.window_size().0 < 520.;
    ui.date_picker(&mut at.date)
        .w(if compact { 139 } else { 155 });
    ui.time_input(&mut at.time)
        .w(if compact { 81 } else { 110 });
}

#[derive(Clone, Copy, Default, Hash, PartialEq, Eq, Debug)]
enum Page {
    #[default]
    Tasks,
    Journal,
    Alarms,
    Market,
    Tools,
    Settings,
}

#[derive(Default)]
pub(crate) struct Panel {
    page: Page,
    pairing: Option<sync::PairForm>,
    tasks: tasks::TaskView,
    day: Option<Date>,
    audit: audit::History,
    alarms: alarms::AlarmView,
    watch: watch::View,
    brief: Option<crate::briefing::Slot>,
    verre: verre::Form,
    #[cfg(unix)]
    codex_expanded: bool,
    error: Option<String>,
    saved: Option<(String, i64)>,
    packs: Option<Vec<chime_core::PetPack>>,
}

impl Panel {
    pub(crate) fn error(&mut self, message: String) {
        self.error = Some(message);
    }
    pub(crate) fn show_alarms(&mut self) {
        self.page = Page::Alarms;
        self.alarms.interrupt();
    }
    pub(crate) fn show_market(&mut self) {
        self.page = Page::Market;
        self.brief = None;
        self.watch.interrupt();
    }
    fn result<T>(
        &mut self,
        ui: &mut Ui<'_>,
        outcome: Result<T, String>,
        success: &str,
    ) -> Option<T> {
        ui.request_repaint();
        match outcome {
            Ok(value) => {
                self.error = None;
                self.saved = Some((success.to_string(), now_ms() + 3200));
                ui.waker().wake();
                Some(value)
            }
            Err(e) => {
                self.error(e);
                None
            }
        }
    }
}

impl Chime {
    pub(crate) fn panel_ui(&mut self, ui: &mut Ui<'_>) {
        let now = now_ms();
        let demo = self.profile.is_demo();
        let due = self.desk.data().reminders.unacknowledged().len();
        let theme = ui.theme();
        ui.request_repaint_after(Duration::from_millis(
            (MINUTE - now.rem_euclid(MINUTE)) as u64,
        ));
        ui.column().fill().children(|ui| {
            ui.column()
                .w_fill()
                .gap(12)
                .px(20)
                .py(14)
                .bg_surface()
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(9).children(|ui| {
                        ui.image(&self.bitmap).size(38, 38).alt("Chime");
                        ui.text("Chime").text_size(21).font_bold();
                        if demo {
                            ui.badge("演示").warning();
                        }
                        ui.spacer();
                        ui.text(heading(now)).text_sm().muted();
                        if icon_button(ui, "一行速记", IconName::Plus) {
                            ui.open_window(quick::quick_window(), quick::quick_options());
                        }
                        let pet_visible = ui.is_window_open(pet());
                        let (label, icon) = if pet_visible {
                            ("收起桌宠", IconName::EyeOff)
                        } else {
                            ("显示桌宠", IconName::Eye)
                        };
                        if icon_button(ui, label, icon) {
                            let result = self.set_pet(!pet_visible);
                            self.panel.result(
                                ui,
                                result,
                                if pet_visible {
                                    "已收起桌宠"
                                } else {
                                    "已显示桌宠"
                                },
                            );
                        }
                    });
                    ui.segmented(&mut self.panel.page)
                        .w_fill()
                        .children(|group| {
                            group.item(Page::Tasks, "待办").icon(IconName::Checklist);
                            group.item(Page::Journal, "记录").icon(IconName::History);
                            group.item(Page::Alarms, "提醒").icon(IconName::Bell);
                            group.item(Page::Market, "盯盘").icon(IconName::Wallet);
                            group.item(Page::Tools, "工具").icon(IconName::Folder);
                            group.item(Page::Settings, "设置").icon(IconName::Settings);
                        });
                });
            ui.separator();
            if self.panel.page != Page::Settings {
                self.panel.verre.cancel();
            }
            if let Some(error) = &self.panel.error {
                if ui.alert(error).danger().closable().closed() {
                    self.panel.error = None;
                }
            }
            if due > 0 && (self.panel.page != Page::Alarms || self.panel.alarms.editing()) {
                let bg = warm(ui);
                let color = amber(ui);
                ui.row()
                    .bg(bg)
                    .w_fill()
                    .gap(10)
                    .px(20)
                    .py(7)
                    .items_center()
                    .children(|ui| {
                        ui.icon(IconName::Bell).text_color(color);
                        ui.text(format!("{due} 条提醒待处理"))
                            .text_color(color)
                            .font_medium();
                        ui.spacer();
                        if ui.button("查看提醒").small().outline().clicked() {
                            self.panel.show_alarms();
                        }
                    });
            }
            let key = (
                self.panel.page,
                self.panel.tasks.key(),
                self.panel.alarms.editing(),
                self.panel.audit.show,
                self.panel.watch.editing(),
                self.panel.brief,
            );
            ui.key(key, |ui| {
                ui.scroll()
                    .fill()
                    .px(20)
                    .py(16)
                    .gap(14)
                    .children(|ui| match self.panel.page {
                        Page::Tasks => {
                            #[cfg(unix)]
                            self.codex_strip(ui);
                            self.verre_strip(ui);
                            self.tasks_ui(ui, now)
                        }
                        Page::Journal => self.journal_ui(ui, now),
                        Page::Alarms => self.alarms_ui(ui, now),
                        Page::Market => self.market_ui(ui, now),
                        Page::Tools => self.tools_ui(ui),
                        Page::Settings => self.settings_ui(ui, now),
                    });
            });
            ui.separator();
            ui.row()
                .w_fill()
                .items_center()
                .gap(7)
                .px(20)
                .py(9)
                .bg_surface()
                .children(|ui| {
                    let action = match self.panel.page {
                        Page::Tasks => self.panel.tasks.save_action(),
                        Page::Market if self.panel.watch.editing() => {
                            Some(("目标价必填", "保存价位"))
                        }
                        Page::Alarms if self.panel.alarms.editing() => {
                            Some(("提醒按本机时区安排", "保存提醒"))
                        }
                        _ => None,
                    };
                    if let Some((hint, label)) = action {
                        ui.text(hint).text_sm().muted();
                        ui.spacer();
                        if ui.button(label).icon(IconName::Check).primary().clicked() {
                            if self.panel.page == Page::Tasks {
                                self.submit_task_form(ui, now)
                            } else if self.panel.page == Page::Market {
                                self.submit_price(ui, now)
                            } else {
                                self.submit_alarm(ui, now)
                            }
                        }
                    } else if let Some((text, end)) =
                        self.panel.saved.as_ref().filter(|(_, end)| *end > now)
                    {
                        ui.request_repaint_after(Duration::from_millis((*end - now) as u64));
                        ui.icon(IconName::Check).size(15).text_color(theme.accent);
                        ui.text(text).text_sm().text_color(theme.accent).truncate();
                    } else if self.background.error.is_some()
                        && self.panel.page != Page::Settings
                        && self.desk.data().sync.room().is_some()
                    {
                        let caution = amber(ui);
                        ui.text("已保存在本机，等待重试同步")
                            .text_sm()
                            .text_color(caution);
                        ui.spacer();
                        if ui.button("检查连接").small().ghost().clicked() {
                            self.panel.page = Page::Settings;
                        }
                    } else if let Some(next) = self.desk.data().reminders.upcoming().first() {
                        ui.icon(IconName::Clock)
                            .size(14)
                            .text_color(theme.muted_foreground);
                        ui.text(format!("{}  ·  {}", short(next.due_ms), next.title))
                            .text_sm()
                            .muted()
                            .truncate()
                            .w_fill();
                        if icon_button(ui, "查看提醒计划", IconName::ChevronRight) {
                            self.panel.show_alarms();
                        }
                    } else {
                        ui.icon(IconName::Check).size(14).text_color(theme.accent);
                        ui.text(if demo {
                            "演示工作区，退出后清除"
                        } else {
                            "已保存在本机"
                        })
                        .text_sm()
                        .muted();
                    }
                });
        });
    }
}
