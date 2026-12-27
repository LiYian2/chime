use super::*;
use crate::workspace::home;
use chime_core::{discover_petdex_packs, format_price, AlertDirection};

impl Chime {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui<'_>, now: i64) {
        let tray = self.platform.as_ref().is_some_and(|p| p.tray_available());
        let demo = self.profile.is_demo();
        self.sync_card(ui);
        ui.card().w_fill().gap(12).p(15).children(|ui| {
            section(ui, "桌宠与入口");
            let mut visible = self.desk.data().preferences.show_pet;
            if ui.switch(&mut visible, "显示桌宠").changed() {
                let result = self.set_pet(visible);
                self.panel.result(ui, result, "桌宠偏好已保存");
            }
            if visible
                && ui
                    .switch(&mut self.through, "鼠标穿透，本次运行有效")
                    .changed()
            {
                ui.waker().wake();
            }
            ui.text(if tray {
                "点击桌宠或从菜单栏打开主面板。拖动桌宠上方的标签可以移动它。"
            } else {
                "托盘不可用时，关掉面板会保留桌宠。再次启动也能唤回面板。"
            })
            .text_sm()
            .muted();
            if ui.button("查看本机角色包").outline().small().clicked() {
                self.panel.packs = Some(
                    home()
                        .map(|h| {
                            discover_petdex_packs(&[h.join(".petdex/pets"), h.join(".codex/pets")])
                        })
                        .unwrap_or_default(),
                );
            }
            if let Some(packs) = &self.panel.packs {
                ui.text(format!("找到 {} 个角色包，当前使用静态形象。", packs.len()))
                    .muted()
                    .text_sm();
                for pack in packs {
                    ui.text(&pack.display_name).text_sm();
                }
            }
        });
        ui.card().w_fill().gap(10).p(15).children(|ui| {
            section(ui, "提醒方式");
            let mut enabled = self.desk.data().preferences.notifications;
            if ui
                .switch(&mut enabled, "使用静默系统通知")
                .disabled(demo)
                .changed()
            {
                let result = self.notifications_enabled(enabled, now);
                self.panel.result(ui, result, "通知偏好已保存");
            }
            if let Some(p) = &self.platform {
                let state = if demo {
                    "演示模式仅显示本地提示"
                } else {
                    p.notification_status()
                };
                ui.text(state).text_sm().muted();
            }
            ui.text(concat!(
                "系统通知关闭或未授权时，会在桌面显示小提示。",
                "退出 Chime 后，下次启动会检查错过的提醒。"
            ))
            .text_sm()
            .muted();
        });
        ui.card().w_fill().gap(10).p(15).children(|ui| {
            section(
                ui,
                if demo {
                    "临时工作区"
                } else {
                    "本机工作区"
                },
            );
            ui.text(self.desk.path().display()).text_sm().selectable();
            ui.text(format!("设备  ·  {}", self.desk.device_id()))
                .text_sm()
                .muted()
                .selectable();
            if let Some(path) = &self.profile.exchange {
                ui.separator();
                ui.text("手动交换待办、步骤和价位规则").font_semibold();
                ui.text(path.display()).text_sm().muted().selectable();
                ui.text("这种手动交换不包含日志与提醒。请避免两台设备同时写入。")
                    .text_sm()
                    .muted();
                if ui
                    .button("交换共享文件")
                    .icon(IconName::Refresh)
                    .outline()
                    .clicked()
                {
                    let result = self.desk.exchange(path, now);
                    self.panel.result(ui, result, "已交换待办与价位规则");
                }
            }
        });
        if self.desk.data().alerts.iter().any(|a| !a.deleted) {
            self.prices(ui, now);
        }
        if ui.button("退出 Chime").outline().w_fill().clicked() {
            ui.quit();
        }
    }

    fn notifications_enabled(&mut self, enabled: bool, now: i64) -> Result<(), String> {
        if enabled {
            self.platform
                .as_ref()
                .ok_or("系统通知暂不可用")?
                .request_permission()?;
        }
        self.desk.save(now, |w, _| {
            w.preferences.notifications = enabled;
            Ok(())
        })
    }

    fn prices(&mut self, ui: &mut Ui<'_>, now: i64) {
        let mut acknowledge = None;
        ui.card().w_fill().gap(10).p(15).children(|ui| {
            section(ui, "价位规则");
            ui.text("这里显示已保存的规则和确认状态，尚未接入实时行情。")
                .muted()
                .text_sm();
            for a in self.desk.data().alerts.iter().filter(|a| !a.deleted) {
                ui.separator();
                ui.text(format!("{}  ·  {}", a.code, a.name))
                    .font_semibold();
                let direction = match a.direction {
                    AlertDirection::BuyBelow => "向下",
                    AlertDirection::SellAbove => "向上",
                };
                ui.text(format!(
                    "{}关注  {}  ·  接近范围 {}%",
                    direction,
                    format_price(a.target_price, &a.code),
                    a.buffer_percent
                ));
                if !a.thesis.is_empty() {
                    ui.text(&a.thesis).muted().text_sm();
                }
                if !a.analysis_source.is_empty() {
                    ui.text(format!("来源  ·  {}", a.analysis_source))
                        .text_sm()
                        .muted();
                }
                if !a.planned_qty.is_empty() {
                    ui.text(format!("计划数量  ·  {}", a.planned_qty))
                        .text_sm()
                        .muted();
                }
                if let Some(p) = a.last_price {
                    ui.text(format!("记录价格  {}", format_price(p, &a.code)))
                        .text_sm();
                }
                if a.acknowledged_at_ms.is_some() {
                    ui.badge("已确认").success();
                } else if a.triggered_at_ms.is_some()
                    && a.is_enabled
                    && ui.button("知道了").small().outline().clicked()
                {
                    acknowledge = Some(a.id.clone());
                }
            }
        });
        if let Some(id) = acknowledge {
            let result = self.desk.save(now, |w, _| {
                let a = w
                    .alerts
                    .iter_mut()
                    .find(|a| a.id == id)
                    .ok_or("找不到这条价位规则")?;
                a.acknowledged_at_ms = Some(now);
                Ok(())
            });
            self.panel.result(ui, result, "已确认价位提醒");
        }
    }
}
