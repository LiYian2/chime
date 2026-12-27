use super::*;
use crate::replica::SyncConfig;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Route {
    Direct,
    Host,
    Relay,
}
pub(super) struct PairForm {
    route: Route,
    alias: String,
    room: String,
}

impl PairForm {
    fn new(mode: &SyncConfig) -> Self {
        Self {
            route: match mode {
                SyncConfig::Host { .. } => Route::Host,
                SyncConfig::Off if cfg!(target_os = "linux") => Route::Host,
                SyncConfig::Relay { .. } => Route::Relay,
                _ => Route::Direct,
            },
            alias: match mode {
                SyncConfig::Ssh { alias, .. } | SyncConfig::Relay { alias, .. } => alias.clone(),
                _ => String::new(),
            },
            room: mode.room().unwrap_or("main").into(),
        }
    }
    fn settings(&self) -> SyncConfig {
        match self.route {
            Route::Host => SyncConfig::host(&self.room),
            Route::Direct => SyncConfig::ssh(&self.alias, &self.room),
            Route::Relay => SyncConfig::relay(&self.alias, &self.room),
        }
    }
    fn edit(&mut self, ui: &mut Ui<'_>) {
        if ui.segmented(&mut self.route).w_fill().children(|g| {
            g.item(Route::Direct, "连接 Ubuntu");
            g.item(Route::Host, "本机接收");
            g.item(Route::Relay, "独立中转");
        }) {
            self.alias.clear();
        }
        if self.route == Route::Host {
            ui.text("在 Ubuntu 上选择此项。另一台电脑通过已有的 SSH 连接交换记录。")
                .text_sm()
                .muted();
        } else {
            ui.text("SSH 主机别名").font_medium().text_sm();
            ui.text_input(&mut self.alias)
                .aria_label("SSH 主机别名")
                .placeholder("已配置免密登录的主机名")
                .w_fill();
        }
        if self.route == Route::Relay {
            let caution = amber(ui);
            ui.text("两端通过 SSH 连接。服务器以明文保存变更记录。")
                .text_color(caution)
                .text_sm();
        }
        ui.text("同步组名").font_medium().text_sm();
        ui.text_input(&mut self.room)
            .aria_label("同步组名")
            .placeholder("两台电脑填写相同组名")
            .w_fill();
        ui.text("两台设备将合并待办、进度、提醒、HPC 模板和价位规则，包括操作人和删除历史。桌宠与通知偏好留在本机。").text_sm().muted();
    }
}
impl Chime {
    pub(super) fn sync_card(&mut self, ui: &mut Ui<'_>) {
        if self.profile.is_demo() {
            return;
        }
        let config = &self.desk.data().sync;
        let off = config == &SyncConfig::Off;
        let previous = self.desk.data().preferences.paused.as_ref();
        let mut next = None;
        ui.card().w_fill().gap(10).p(15).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                section(ui, "设备同步");
                ui.spacer();
                if self.panel.pairing.is_some() {
                    return;
                }
                if off {
                    if let Some(mode) = previous {
                        if ui.button("继续同步").small().primary().clicked() {
                            next = Some(mode.clone());
                        }
                    }
                    if ui.button("设置同步").small().outline().clicked() {
                        self.panel.pairing = Some(PairForm::new(previous.unwrap_or(config)));
                    }
                } else if self.background.checking {
                    ui.badge("同步中").primary();
                } else if self.background.error.is_some() {
                    ui.badge("等待重试").warning();
                } else if let Some(report) = &self.background.report {
                    if report.confirmed && report.online {
                        ui.badge("双方已同步").success();
                    } else if report.online {
                        ui.badge("已连接").primary();
                    } else if report.peer.is_some() {
                        ui.badge("对端离线");
                    } else {
                        ui.badge("等待配对");
                    }
                }
            });
            if let Some(form) = &mut self.panel.pairing {
                form.edit(ui);
                let mut cancel = false;
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.spacer();
                    cancel = ui.button("取消设置").ghost().small().clicked();
                    if ui
                        .button(if off { "启用同步" } else { "保存连接" })
                        .primary()
                        .small()
                        .clicked()
                    {
                        next = Some(form.settings());
                    }
                });
                if cancel {
                    self.panel.pairing = None;
                    self.panel.error = None;
                }
                return;
            }
            if off {
                if let Some(mode) = previous {
                    ui.text(format!("已暂停  ·  {}", mode.description()))
                        .w_fill()
                        .truncate()
                        .text_sm()
                        .muted();
                    ui.text("继续同步时会合并暂停期间的修改。")
                        .text_sm()
                        .muted();
                } else {
                    ui.text("在 Mac 和 Ubuntu 间接着上次的进度。离线时仍能记录和接收本机提醒。")
                        .text_sm()
                        .muted();
                }
                return;
            }
            ui.text(config.description())
                .w_fill()
                .truncate()
                .font_medium();
            if let Some(error) = &self.background.error {
                let caution = amber(ui);
                ui.text(error).text_sm().text_color(caution);
                ui.text("更改已保存在本机，恢复连接后会自动重试。")
                    .muted()
                    .text_sm();
            } else if let Some(report) = &self.background.report {
                if !report.confirmed || !report.online {
                    ui.text(report.description()).text_sm().muted();
                }
            } else {
                ui.text("正在核对两台设备的记录…").text_sm().muted();
            }
            if let Some(time) = self.background.checked_at() {
                let detail = if self.background.error.is_some() {
                    "最近连接"
                } else {
                    "上次核对"
                };
                ui.text(format!("{detail}  ·  {}", short(time)))
                    .muted()
                    .text_sm();
            }
            ui.row().w_fill().items_center().gap(5).children(|ui| {
                if ui
                    .button("立即同步")
                    .icon(IconName::Refresh)
                    .small()
                    .outline()
                    .disabled(self.background.checking)
                    .clicked()
                {
                    self.background.refresh();
                }
                if ui.button("更改连接").small().ghost().clicked() {
                    self.panel.pairing = Some(PairForm::new(config));
                }
                ui.spacer();
                if ui.button("暂停同步").small().ghost().clicked() {
                    next = Some(SyncConfig::Off);
                }
            });
        });
        if let Some(mode) = next {
            let paused = mode == SyncConfig::Off;
            let unchanged = mode == *config;
            let outcome = self.desk.configure(mode);
            if self
                .panel
                .result(
                    ui,
                    outcome,
                    if paused {
                        "已暂停本机同步，保留现有记录"
                    } else {
                        "已保存连接设置"
                    },
                )
                .is_some()
            {
                self.panel.pairing = None;
                if !unchanged {
                    self.background = Default::default();
                } else if !paused {
                    self.background.refresh();
                }
            }
        }
    }
}
