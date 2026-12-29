use super::*;

impl Chime {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui<'_>, now: i64) {
        let tray = self.platform.as_ref().is_some_and(|p| p.tray_available());
        let demo = self.profile.is_demo();
        self.sync_card(ui);
        #[cfg(unix)]
        if !demo {
            self.phone_card(ui);
            ui.card().w_fill().gap(8).p(15).children(|ui| {
                section(ui, "手机推送  ·  ntfy");
                ui.text(self.push.status()).font_medium();
                ui.text(concat!(
                    "只发送提醒类型和数量。在两台电脑配置相同的 push.json，",
                    "重启后生效。请在 Chime 或手机网页确认。"
                ))
                .text_sm()
                .muted();
            });
        }
        self.quick_settings(ui, now);
        self.clipboard_settings(ui);
        if !demo {
            #[cfg(unix)]
            self.codex_card(ui);
            self.verre_card(ui);
        }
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
            self.pet_picker(ui, now);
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
            ui.text(concat!("Chime  ", env!("CARGO_PKG_VERSION")))
                .text_sm()
                .muted();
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
        if ui.button("退出 Chime").outline().w_fill().clicked() {
            ui.quit();
        }
    }

    fn pet_picker(&mut self, ui: &mut Ui<'_>, now: i64) {
        if let Some(packs) = self.sprites.take_catalog() {
            self.panel.packs = Some(packs);
        }
        let prefs = &self.desk.data().preferences;
        let mut selected = prefs.pet_pack.clone();
        let mut paused = prefs.pet_paused;
        ui.row().items_center().w_fill().gap(8).children(|ui| {
            ui.text("本机角色").font_semibold();
            ui.spacer();
            if selected.is_some() && ui.button("使用静态图").small().outline().clicked() {
                selected = None;
            }
            let loading = self.sprites.loading();
            let refresh = ui
                .button("刷新角色")
                .small()
                .outline()
                .disabled(loading)
                .clicked();
            if refresh || (self.panel.packs.is_none() && !loading) {
                self.sprites.refresh();
                ui.waker().wake();
            }
        });
        if let Some(packs) = &self.panel.packs {
            if packs.is_empty() {
                ui.text("未找到角色包。安装 Petdex 或 Codex 角色后可刷新。")
                    .muted()
                    .text_sm();
            }
            for pack in packs {
                ui.key(&pack.id, |ui| {
                    ui.row().items_center().gap(8).children(|ui| {
                        let current = selected.as_ref() == Some(&pack.id);
                        if ui
                            .button(&pack.display_name)
                            .small()
                            .outline()
                            .disabled(current)
                            .clicked()
                        {
                            selected = Some(pack.id.clone());
                        }
                        if current {
                            ui.badge("已选");
                        }
                    });
                });
            }
        }
        if self.sprites.loading() {
            ui.text("正在读取本机角色…").muted().text_sm();
        } else if let Some(reason) = self.sprites.error() {
            let danger = ui.theme().danger;
            ui.text(format!("{reason}，暂用静态图。"))
                .text_sm()
                .text_color(danger);
        } else if selected.is_some() && !prefs.show_pet {
            ui.text("显示桌宠后加载所选角色。").muted().text_sm();
        }
        if selected.is_some() {
            ui.switch(&mut paused, "暂停动画");
        }
        if selected != prefs.pet_pack || paused != prefs.pet_paused {
            let result = self.desk.save(now, |w, _| {
                w.preferences.pet_pack = selected;
                w.preferences.pet_paused = paused;
                Ok(())
            });
            self.panel.result(ui, result, "本机角色偏好已保存");
        }
    }

    #[cfg(unix)]
    fn phone_card(&mut self, ui: &mut Ui<'_>) {
        ui.card().w_fill().p(15).gap(10).children(|ui| {
            let mut stop = false;
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                section(ui, "手机访问");
                ui.spacer();
                if self.phone.is_some() {
                    stop = ui.button("停止连接").small().outline().clicked();
                } else if ui.button("开启手机连接").small().outline().clicked() {
                    match crate::phone::Phone::start(&self.profile.dir, ui.waker()) {
                        Ok(p) => {
                            self.phone = Some(p);
                            self.panel.error = None;
                        }
                        Err(e) => self.panel.error(e),
                    }
                }
            });
            if stop {
                self.phone = None;
            }
            let Some(phone) = &mut self.phone else {
                ui.text("在手机上记进度、改提醒、确认价位。需通过 SSH 转发本机端口 8765。")
                    .muted()
                    .text_sm();
                return;
            };
            let Some(s) = &phone.session else {
                ui.text("正在开启本机连接…").muted().text_sm();
                return;
            };
            ui.text(format!(
                "在手机 SSH 客户端将本地端口 {} 转发到这台电脑的 127.0.0.1:{}，再用手机浏览器打开",
                s.port, s.port
            ))
            .text_sm();
            ui.text(format!("http://127.0.0.1:{}/", s.port))
                .selectable()
                .font_medium();
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if ui
                    .button(if phone.reveal {
                        "隐藏连接码"
                    } else {
                        "显示连接码"
                    })
                    .small()
                    .ghost()
                    .clicked()
                {
                    phone.reveal = !phone.reveal;
                }
                ui.spacer();
                if ui.button("复制连接码").small().primary().clicked() {
                    ui.copy_text(&s.token);
                    self.panel.saved = Some(("连接码已复制，请勿分享".into(), now_ms() + 3200));
                }
            });
            if phone.reveal {
                ui.text(&s.token).text_sm().selectable();
            }
            ui.text("知道连接码且能访问此端口的人可以读写。停止连接或退出 Chime 后失效。")
                .muted()
                .text_sm();
        });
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
}
