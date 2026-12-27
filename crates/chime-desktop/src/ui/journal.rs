use super::*;
use crate::calendar::{date_at, day_key, record_time};
use chime_core::tasks::{Activity, JournalEntry, TaskBook};

impl Chime {
    pub(super) fn journal_ui(&mut self, ui: &mut Ui<'_>, now: i64) {
        ui.segmented(&mut self.panel.audit.show)
            .w_fill()
            .children(|g| {
                g.item(false, "每日进度");
                g.item(true, "修改记录");
            });
        if self.panel.audit.show {
            self.panel.audit.render(ui, &self.desk);
            return;
        }
        let today = date_at(now);
        let mut day = self.panel.day.unwrap_or(today);
        ui.row().w_fill().items_center().gap(7).children(|ui| {
            if icon_button(ui, "前一天", IconName::ChevronLeft) {
                day = day.add_days(-1);
            }
            let mut selected = Some(day);
            if ui
                .date_picker(&mut selected)
                .max(today)
                .w(157)
                .aria_label("记录日期")
                .changed()
            {
                day = selected.unwrap_or(today);
            }
            if ui
                .button("后一天")
                .icon(IconName::ChevronRight)
                .small()
                .icon_only()
                .tooltip("后一天")
                .ghost()
                .disabled(day >= today)
                .clicked()
            {
                day = day.add_days(1);
            }
            ui.spacer();
            if ui.button("今天").small().outline().clicked() {
                day = today;
            }
        });
        self.panel.day = (day != today).then_some(day);
        let book = &self.desk.data().tasks;
        let day = day_key(day);
        let entries: Vec<_> = book.for_day(&day).collect();
        if entries.is_empty() {
            ui.column()
                .w_fill()
                .gap(10)
                .py(35)
                .items_center()
                .children(|ui| {
                    ui.icon(IconName::History).size(30);
                    ui.text("这天还没有记录").font_semibold();
                    ui.text("勾选步骤、记进度和回答问题都会出现在这里。")
                        .muted()
                        .text_sm();
                    if let Some(last) = book
                        .entries
                        .iter()
                        .rev()
                        .find(|e| e.stamp.day.as_str() < day.as_str())
                    {
                        if ui
                            .button(format!("上次记录  ·  {}", last.stamp.day))
                            .outline()
                            .small()
                            .clicked()
                        {
                            self.panel.day = parse_day(&last.stamp.day);
                        }
                    }
                });
        } else {
            let tasks: std::collections::HashSet<_> = entries.iter().map(|e| &e.todo_id).collect();
            section(
                ui,
                &format!("{} 条记录  ·  {} 件待办", entries.len(), tasks.len()),
            );
            for e in entries {
                if entry(ui, book, e, true) {
                    self.panel.open_task(&e.todo_id);
                }
            }
        }
    }
}
fn parse_day(s: &str) -> Option<Date> {
    let mut parts = s.split('-');
    Date::new(
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    )
}

pub(super) fn entry(ui: &mut Ui<'_>, book: &TaskBook, e: &JournalEntry, daily: bool) -> bool {
    let mut open = false;
    let accent = ui.theme().accent;
    let time = if daily {
        record_time(&e.stamp)
    } else {
        format!("{}  {}", e.stamp.day, record_time(&e.stamp))
    };
    ui.key(&e.id, |ui| {
        ui.card().w_fill().p(13).gap(7).children(|ui| {
            ui.row().items_center().w_fill().gap(10).children(|ui| {
                ui.text(&time)
                    .tabular_nums(true)
                    .font_semibold()
                    .text_sm()
                    .text_color(accent);
                if daily {
                    ui.text(&e.todo_title).font_semibold().w_fill().truncate();
                    if book.get(&e.todo_id).is_some() {
                        open = icon_button(ui, "回到待办", IconName::ChevronRight);
                    } else {
                        ui.badge("已删除");
                    }
                }
            });
            if let Some(step) = &e.step_title {
                if !matches!(e.kind, Activity::StepCompleted(_)) {
                    ui.text(format!("步骤  ·  {step}")).text_sm().muted();
                }
            }
            match &e.kind {
                Activity::TodoCompleted(done) => {
                    ui.text(if *done {
                        "完成待办"
                    } else {
                        "重新打开待办"
                    });
                }
                Activity::StepCompleted(done) => {
                    let action = if *done {
                        "完成步骤"
                    } else {
                        "撤销步骤完成"
                    };
                    ui.text(format!(
                        "{action}  ·  {}",
                        e.step_title.as_deref().unwrap_or_default()
                    ));
                }
                Activity::Progress(p) => {
                    for (label, value) in [
                        ("位置", &p.position),
                        ("进展", &p.note),
                        ("问题", &p.question),
                        ("下一步", &p.next_action),
                    ] {
                        if !value.is_empty() {
                            ui.text(format!("{label}  ·  {value}")).selectable();
                        }
                    }
                }
                Activity::Answer {
                    question_id,
                    answer,
                } => {
                    if let Some(q) = book
                        .for_task(&e.todo_id)
                        .find(|q| q.id == *question_id)
                        .and_then(|q| q.question())
                    {
                        ui.text(format!("问题  ·  {q}")).muted().selectable();
                    }
                    ui.text(format!("已解决  ·  {answer}")).selectable();
                }
            }
        });
    });
    open
}
