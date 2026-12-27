use super::*;
use crate::{
    briefing::{self, Focus, Message, Schedule, Slot},
    exchange::shanghai,
    floating, notice, panel_options, price_notice, AppControl, Window,
};
use chrono::Timelike;

#[derive(Default)]
pub(crate) struct Briefs {
    schedule: Schedule,
    popup: Option<(Message, i64)>,
    retry: i64,
}

pub(crate) fn popup() -> Window {
    Window::named("briefing")
}

impl Slot {
    pub(super) fn current(now: i64) -> Self {
        match shanghai(now).map(|t| t.hour() * 60 + t.minute()) {
            Some(840..900) => Self::Focus,
            Some(900..) => Self::Close,
            _ => Self::Morning,
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::Morning => "chime-morning",
            Self::Focus => "chime-focus",
            Self::Close => "chime-close",
        }
    }
    pub(crate) fn from_id(key: &str) -> Option<Self> {
        [Self::Morning, Self::Focus, Self::Close]
            .into_iter()
            .find(|s| s.id() == key)
    }
    fn title(self) -> &'static str {
        match self {
            Self::Morning => "盘前简报",
            Self::Focus => "尾盘关注",
            Self::Close => "收盘复盘",
        }
    }
}
impl Message {
    fn title(&self) -> &'static str {
        if self.calendar_year.is_some() {
            "休市日历待更新"
        } else {
            self.slot.title()
        }
    }
}

impl Panel {
    pub(crate) fn show_brief(&mut self, slot: Slot) {
        self.show_market();
        self.brief = Some(slot);
    }
}

impl Chime {
    pub(crate) fn check_brief(&mut self, app: &mut AppControl<'_>, now: i64) -> Option<i64> {
        if self.profile.is_demo() {
            return None;
        }
        if now < self.briefs.retry {
            return Some(self.briefs.retry);
        }
        if let Err(e) = self.market.poll_reference(&self.desk, now) {
            self.panel.error(e);
        }
        let role = self.background.market_role(&self.desk, now);
        let plan = match self
            .briefs
            .schedule
            .tick(&mut self.desk, &self.market, role, now)
        {
            Ok(plan) => plan,
            Err(e) => {
                self.panel.error(format!("微简报未能保存。{e}"));
                self.briefs.retry = now + 15_000;
                return Some(self.briefs.retry);
            }
        };
        if plan.request_sync {
            self.background.refresh()
        }
        if plan.fetch_reference {
            self.market.request_reference(&self.desk, now, app.waker())
        }
        if let Some(msg) = plan.message {
            if self.desk.data().preferences.notifications {
                if let Some(platform) = &self.platform {
                    match platform.notify(msg.slot.id(), msg.title(), &msg.body) {
                        Ok(()) => return plan.next,
                        Err(e) => self.panel.error(format!("{e}。已切换到桌面提示。")),
                    }
                }
            }
            self.briefs.popup = Some((msg, now + 15_000));
            if !app.windows().contains(&popup()) {
                app.open_window(popup(), floating("Chime 微简报", 352., 124.));
            }
        }
        plan.next
    }

    pub(crate) fn brief_popup(&mut self, ui: &mut Ui<'_>) {
        let now = now_ms();
        let Some((msg, until)) = self.briefs.popup.as_ref().filter(|(_, until)| *until > now)
        else {
            ui.close_window();
            return;
        };
        if let Some(screen) = ui.window_monitor() {
            let a = screen.work_area;
            let above = [notice(), price_notice()]
                .iter()
                .filter(|w| ui.is_window_open(**w))
                .count();
            ui.set_window_position(a.x + a.w - 376., a.y + 24. + 132. * above as f32);
        }
        ui.request_repaint_after(Duration::from_millis((until - now) as u64));
        let mut hide = false;
        let (_, hit) = ui.card().fill().p(14).gap(6).children_with_response(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                let accent = ui.theme().accent;
                ui.icon(IconName::History).text_color(accent);
                ui.text(msg.title()).font_semibold();
                ui.spacer();
                hide = icon_button(ui, "收起简报", IconName::Close);
            });
            ui.text(&msg.body).text_sm().w_fill();
            ui.text("点击查看详情").text_sm().muted();
        });
        if hide {
            ui.close_window()
        } else if clicked(ui, hit) {
            self.panel.show_brief(msg.slot);
            ui.open_window(Window::MAIN, panel_options());
            ui.close_window();
        }
    }

    pub(super) fn brief_panel(&mut self, ui: &mut Ui<'_>, now: i64, mut slot: Slot) {
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            section(ui, "微简报");
            ui.text("上海时间").muted().text_sm();
            ui.spacer();
            if ui.button("返回盯盘").small().outline().clicked() {
                self.panel.show_market();
                ui.request_repaint();
            }
        });
        if self.panel.brief.is_none() {
            return;
        }
        let original = self.desk.data().preferences.brief;
        let mut prefs = original;
        ui.card().w_fill().p(12).gap(9).children(|ui| {
            ui.row().w_fill().gap(16).items_center().children(|ui| {
                ui.switch(&mut prefs.morning, "09:10 盘前");
                ui.switch(&mut prefs.close, "15:05 收盘");
            });
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                ui.text("尾盘关注").text_sm().muted();
                ui.segmented(&mut prefs.focus).w_fill().children(|g| {
                    g.item(Focus::Off, "关闭");
                    g.item(Focus::At1450, "14:50");
                    g.item(Focus::At1455, "14:55");
                });
            });
            ui.text("本机仅在交易日有内容时提示。尾盘关注在 14:57 前结束。")
                .text_sm()
                .muted();
        });
        if prefs != original {
            let r = self.desk.save(now, |w, _| {
                w.preferences.brief = prefs;
                Ok(())
            });
            self.panel.result(ui, r, "已更新本机简报时间");
        }
        ui.segmented(&mut slot).w_fill().children(|g| {
            g.item(Slot::Morning, "盘前");
            g.item(Slot::Focus, "尾盘");
            g.item(Slot::Close, "收盘");
        });
        self.panel.brief = Some(slot);
        let r = match briefing::report(&self.desk, &self.market, slot, now) {
            Ok(r) => r,
            Err(e) => {
                ui.alert(e).danger();
                return;
            }
        };
        let day = shanghai(now).map(|t| t.date());
        if let Some(year) = self
            .market
            .session
            .as_ref()
            .ok()
            .and_then(|c| c.needs_update(day?))
        {
            ui.alert(format!("请按交易所公告补齐 {year} 年休市表。在工作区更新 exchange-calendar.json 后重启 Chime。")).warning();
        }
        let line = if !r.trading_day {
            self.market
                .session
                .as_ref()
                .map_or("日历异常", |c| c.status(now))
        } else {
            match slot {
                Slot::Morning => "盘前参考",
                Slot::Focus => "仅使用有效报价",
                Slot::Close => "截至当前的记录",
            }
        };
        ui.text(format!("{}  ·  内地市场  ·  {line}", r.day))
            .muted()
            .text_sm();
        if slot == Slot::Close {
            group(ui, "今日触及", &r.touched, "尚未记录到价");
            group(
                ui,
                "今日推进",
                &r.work,
                "记录进度或完成步骤后，在这里一起回顾",
            );
            return;
        }
        let morning = slot == Slot::Morning;
        let reference = if morning {
            format!(
                "距目标 < 3%   ·   {}",
                r.reference_day
                    .as_ref()
                    .map_or("无前收参考".to_owned(), |d| format!("{d} 收盘"))
            )
        } else {
            "距目标 < 3%".to_owned()
        };
        group(ui, &reference, &r.near, "暂无接近的档位");
        if r.missing > 0 {
            let why = if morning {
                "没有上一交易日收盘记录"
            } else {
                "没有有效报价"
            };
            ui.text(format!("{} 档{why}，未计入距离", r.missing))
                .muted()
                .text_sm();
        }
        group(
            ui,
            if morning {
                "上个交易日待确认"
            } else {
                "待确认"
            },
            &r.pending,
            "没有待确认的提醒",
        );
        if morning {
            group(ui, "72 小时内到期", &r.expiring, "暂无即将到期的档位");
        }
    }
}

fn group(ui: &mut Ui<'_>, title: &str, items: &[String], empty: &str) {
    let bg = mint(ui);
    ui.column()
        .w_fill()
        .p(12)
        .rounded(10)
        .gap(7)
        .bg(bg)
        .children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                ui.text(title).font_semibold();
                ui.spacer();
                ui.text(items.len().to_string()).text_sm().muted();
            });
            if items.is_empty() {
                ui.text(empty).muted().text_sm();
            }
            for item in items {
                ui.text(item).w_fill().selectable();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Profile;
    use cpui::{App, Context, Offscreen};

    struct Pop(Chime);
    impl App for Pop {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.brief_popup(ui)
        }
    }
    #[test]
    fn clicking_a_count_opens_the_corresponding_report_and_dismissal_expires() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::local(dir.path().into());
        let mut app = Pop(Chime::new(profile.open(now_ms()).unwrap(), profile, None));
        let mut ctx = Context::new(light());
        let mut target = Offscreen::new_transparent(352., 124., 1.).unwrap();
        let slot = Slot::Close;
        assert_eq!(Slot::from_id(slot.id()), Some(slot));
        let msg = Message {
            slot,
            calendar_year: None,
            body: "触及 2 档 · 推进 3 件待办".into(),
        };
        app.0.briefs.popup = Some((msg, now_ms() + 15_000));
        ctx.frame(&mut target, &mut app);
        ctx.input.pointer = Some((152., 67.));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        let frame = ctx.frame(&mut target, &mut app);
        assert!(frame.close_window && frame.open_windows.iter().any(|(w, _)| *w == Window::MAIN));
        assert_eq!(app.0.panel.brief, Some(slot));
        app.0.briefs.popup.as_mut().unwrap().1 = now_ms() - 1;
        assert!(ctx.frame(&mut target, &mut app).close_window);
    }
}
