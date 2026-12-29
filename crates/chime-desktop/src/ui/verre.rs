use super::*;
use chime_core::VerreAgentPhase;

#[derive(Default)]
pub(super) struct Form {
    editing: bool,
    input: String,
    remember: bool,
    expanded: bool,
}

impl Form {
    pub(super) fn cancel(&mut self) {
        self.editing = false;
        self.input = String::new();
        self.remember = false;
    }
}

impl Panel {
    pub(crate) fn show_verre(&mut self) {
        self.page = Page::Tasks;
        self.verre.expanded = true;
    }
}

impl Chime {
    pub(crate) fn agent_label(&self) -> Option<String> {
        #[cfg(unix)]
        if let Some(label) = self.codex.pending() {
            return Some(label);
        }
        self.verre.pet_label()
    }
    pub(crate) fn show_agent_activity(&mut self) {
        #[cfg(unix)]
        if self.codex.enabled() {
            self.panel.page = Page::Tasks;
            self.panel.codex_expanded = true;
            if self.verre.pet_label().is_none() {
                return;
            }
        }
        self.panel.show_verre();
    }
    pub(super) fn verre_card(&mut self, ui: &mut Ui<'_>) {
        ui.card().w_fill().p(15).gap(9).children(|ui| {
            let active = self.verre.enabled();
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                section(ui, "Verre · 本机状态");
                ui.spacer();
                if active {
                    if ui.button("断开并忘记").small().outline().clicked() {
                        self.verre.disconnect(&self.profile.dir);
                        if let Some(platform) = self.platform.as_ref() {
                            platform.clear(crate::verre::SYSTEM_ID);
                        }
                        ui.waker().wake();
                    }
                } else if !self.panel.verre.editing && ui.button("连接 Verre").small().outline().clicked() {
                    self.panel.verre.editing = true;
                }
            });
            if self.verre.enabled() {
                ui.text(self.verre.status()).font_medium();
                self.verre_details(ui);
                ui.text("仅统计本次连接实际收到的完成轮次。断线期间不补算。")
                    .muted().text_sm();
            } else if self.panel.verre.editing {
                ui.text("支持 Verre 0.8.7、0.8.8 和 0.8.10。请粘贴本机启动链接，或默认端口的本机会话。").text_sm();
                ui.text("本机授权权限较广。协议会附带标题和预览，Chime 只提取状态，不打开对话、不审批、不回复。").text_sm();
                let form = &mut self.panel.verre;
                let enter = ui.text_input(&mut form.input)
                    .password().aria_label("Verre 本机授权")
                    .placeholder("本机启动链接或会话").w_fill().submitted();
                #[cfg(unix)]
                ui.checkbox(&mut form.remember, "记住授权（本机私有明文文件）");
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui.button("取消").small().ghost().clicked() {
                        form.cancel();
                        self.verre.warning = None;
                    }
                    ui.spacer();
                    if ui.button("只读连接").small().primary().clicked() || enter {
                        self.verre.connect(&form.input, form.remember, ui.waker());
                        form.input = String::new();
                        form.editing = !self.verre.enabled();
                        form.remember = false;
                        ui.waker().wake();
                    }
                });
            } else {
                ui.text("未连接 Verre。连接后仅显示它可见的本机根会话。授权和状态均不参与同步。").muted().text_sm();
            }
            if let Some(warning) = self.verre.warning {
                let color = amber(ui);
                ui.text(warning).text_color(color).text_sm();
            }
        });
    }

    pub(super) fn verre_strip(&mut self, ui: &mut Ui<'_>) {
        if !self.verre.enabled() {
            return;
        }
        let bg = if self.verre.pet_label().is_some() {
            warm(ui)
        } else {
            mint(ui)
        };
        ui.column()
            .w_fill()
            .bg(bg)
            .rounded(9)
            .gap(7)
            .px(12)
            .py(7)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(9).children(|ui| {
                    ui.text("Verre").font_semibold().text_sm();
                    ui.text(self.verre.status()).text_sm().truncate();
                    ui.spacer();
                    let expanded = &mut self.panel.verre.expanded;
                    let label = if *expanded { "收起" } else { "详情" };
                    if ui.button(label).small().ghost().clicked() {
                        *expanded = !*expanded;
                    }
                });
                if self.panel.verre.expanded {
                    self.verre_details(ui);
                }
            });
    }

    fn verre_details(&mut self, ui: &mut Ui<'_>) {
        use VerreAgentPhase::*;
        if let Some(active) = self.verre.summary() {
            ui.text("仅显示本机 Verre 提供的根会话。编号只在本次连接中有效。")
                .muted()
                .text_sm();
            for row in self.verre.sessions() {
                let label = match row.phase {
                    NeedsAttention => "待处理",
                    Question if row.running => "待回答 · 运行中",
                    Question => "待回答",
                    Failed => "失败",
                    Running => "运行中",
                };
                ui.text(format!("{label}　{} #{}", row.agent, row.number))
                    .text_sm();
            }
            if active.pending_count > 0 {
                ui.text("待处理可能是审批或提问，请在 Verre 中查看。")
                    .muted()
                    .text_sm();
            }
        } else {
            ui.text("当前状态未知，可在设置中检查连接。")
                .muted()
                .text_sm();
        }
        if self.verre.completed > 0
            && ui
                .button(format!("已阅 {} 次完成", self.verre.completed))
                .small()
                .outline()
                .clicked()
        {
            self.verre.mark_seen();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::{App, Context, Offscreen};

    struct Card(Chime);
    impl App for Card {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.verre_card(ui);
        }
    }

    #[test]
    fn settings_explain_the_privacy_boundary_and_hide_secrets_from_accessibility() {
        let dir = tempfile::tempdir().unwrap();
        let profile = crate::Profile::local(dir.path().to_owned());
        let desk = profile.open(now_ms()).unwrap();
        let mut app = Card(Chime::new(desk, profile, None));
        let mut ctx = Context::new(light());
        let mut target = Offscreen::new(460., 490., 1.).unwrap();
        ctx.frame(&mut target, &mut app);
        assert!(!app.0.verre.enabled());
        assert!(ctx.accessibility().nodes.iter().any(|(_, node)| node
            .label()
            .or_else(|| node.value())
            .is_some_and(|text| text.contains("未连接 Verre"))));
        let secret = "a".repeat(64);
        app.0.panel.verre.editing = true;
        app.0.panel.verre.input = secret.clone();
        ctx.frame(&mut target, &mut app);
        let tree = ctx.accessibility();
        let labels = tree
            .nodes
            .iter()
            .flat_map(|(_, n)| [n.label(), n.value()])
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(labels.contains("标题和预览"));
        assert!(labels.contains("本机授权"));
        assert!(labels.contains("0.8.10"));
        assert!(!labels.contains(&secret));
        assert!(!dir.path().join("verre.session").exists());
    }
}
