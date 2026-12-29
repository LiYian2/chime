use super::*;
impl Chime {
    pub(super) fn codex_card(&mut self, ui: &mut Ui<'_>) {
        ui.card().w_fill().p(15).gap(9).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                section(ui, "Codex · 本机状态");
                ui.spacer();
                if self.codex.enabled() {
                    if ui.button("停止接收").small().outline().clicked() {
                        self.codex.disable(&self.profile.dir);
                        if let Some(p) = self.platform.as_ref() {
                            p.clear(crate::codex_status::SYSTEM_ID);
                        }
                        self.panel.codex_expanded = false;
                        ui.request_repaint();
                    }
                } else if ui.button("接收 Codex 状态").small().outline().clicked() {
                    self.codex.enable(&self.profile.dir, ui.waker());
                    ui.request_repaint();
                }
            });
            if self.codex.enabled() {
                ui.text(self.codex.connection()).font_medium();
                ui.text("Hooks 需在 Codex 内审核。共享服务只显示连接后收到的状态变化。")
                    .muted()
                    .text_sm();
            } else {
                ui.text("只接收本机状态，不保存对话、不代为审批。关闭后忽略已配置的 Hooks。")
                    .muted()
                    .text_sm();
            }
            if let Some(message) = self.codex.warning {
                let color = amber(ui);
                ui.text(message).text_color(color).text_sm();
            }
        });
    }
    pub(super) fn codex_strip(&mut self, ui: &mut Ui<'_>) {
        if !self.codex.enabled() {
            return;
        }
        let bg = if self.codex.pending().is_some() {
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
                    ui.text("Codex").font_semibold().text_sm();
                    ui.text(self.codex.summary()).text_sm().w_fill().truncate();
                    let open = &mut self.panel.codex_expanded;
                    let action = if *open {
                        "收起会话"
                    } else {
                        "会话详情"
                    };
                    if ui.button(action).small().ghost().clicked() {
                        *open = !*open;
                    }
                });
                if self.panel.codex_expanded {
                    ui.text(self.codex.connection()).text_sm().muted();
                    for line in self.codex.rows() {
                        ui.text(line).text_sm();
                    }
                    ui.text("编号仅本次启动有效，时间为状态更新时间。审批请求请到 Codex 核对。")
                        .muted()
                        .text_sm();
                }
            });
    }
}
