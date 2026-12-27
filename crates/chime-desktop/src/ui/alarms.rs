use super::*;
use crate::{
    calendar::{date_at, full, DAY, HOUR},
    replica::HpcPreset,
    workspace::Desk,
};
use chime_core::{
    reminders::{
        preview_hpc, Occurrence, OccurrenceStatus, Reminder, ReminderBook, ReminderKind,
        ReminderStatus,
    },
    TodoRecord,
};
use cpui::Time;

const LEADS: [(i64, &str); 4] = [
    (DAY, "1 天"),
    (2 * HOUR, "2 小时"),
    (15 * MINUTE, "15 分钟"),
    (MINUTE, "1 分钟"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Template {
    Once,
    Queue,
    Allocation,
}

#[derive(PartialEq)]
struct Original {
    reminder: Reminder,
    open: Vec<Occurrence>,
}
impl Original {
    fn capture(r: &Reminder, book: &ReminderBook) -> Self {
        Self {
            reminder: r.clone(),
            open: book
                .occurrences
                .iter()
                .filter(|o| {
                    o.reminder_id == r.id
                        && matches!(
                            o.status,
                            OccurrenceStatus::Pending | OccurrenceStatus::Fired
                        )
                })
                .cloned()
                .collect(),
        }
    }
}

struct Form {
    template: Template,
    original: Option<Original>,
    original_preset: Option<HpcPreset>,
    title: String,
    task: Option<String>,
    when: Moment,
    until: Moment,
    fixed_end: bool,
    days: i32,
    hours: i32,
    leads: Vec<i64>,
    use_as_default: bool,
}

impl Form {
    fn new(template: Template, now: i64) -> Self {
        let (title, due) = match template {
            Template::Once => ("", now + 30 * MINUTE),
            Template::Queue => ("HPC 排队", now + HOUR),
            Template::Allocation => ("HPC 资源", now),
        };
        Self {
            template,
            original: None,
            original_preset: None,
            title: title.into(),
            task: None,
            when: Moment::from_ms(due),
            until: Moment::from_ms(now + 7 * DAY),
            fixed_end: false,
            days: 7,
            hours: 0,
            leads: vec![DAY, 2 * HOUR],
            use_as_default: false,
        }
    }

    fn preset(mut self, hpc: &HpcPreset) -> Self {
        if self.template == Template::Allocation {
            self.original_preset = Some(hpc.clone());
            self.days = hpc.days;
            self.hours = hpc.hours;
            self.leads.clone_from(&hpc.leads);
        }
        self
    }
    fn grant(queue: &Reminder, book: &ReminderBook, now: i64) -> Self {
        let mut form = Self::new(Template::Allocation, now);
        form.original = Some(Original::capture(queue, book));
        if queue.title != "HPC 排队" {
            form.title.clone_from(&queue.title);
        }
        form
    }

    fn edit(r: &Reminder, book: &ReminderBook, now: i64) -> Self {
        let original = Original::capture(r, book);
        let next = original
            .open
            .iter()
            .filter(|o| o.status == OccurrenceStatus::Pending)
            .map(|o| o.due_ms)
            .min();
        let mut form = match &r.kind {
            ReminderKind::Once => Self::new(Template::Once, now),
            ReminderKind::HpcQueue => Self::new(Template::Queue, now),
            ReminderKind::HpcAllocation {
                start_ms,
                expires_at_ms,
                leads_ms,
            } => Self {
                fixed_end: true,
                until: Moment::from_ms(*expires_at_ms),
                leads: leads_ms.clone(),
                ..Self::new(Template::Allocation, *start_ms)
            },
        };
        form.title.clone_from(&r.title);
        form.original = Some(original);
        form.task.clone_from(&r.todo_id);
        if form.template != Template::Allocation {
            if let Some(at) = next.filter(|at| *at > now) {
                form.when = Moment::from_ms(at);
            }
        }
        form
    }

    fn preview(&self, now: i64) -> Result<(i64, i64, Vec<i64>), String> {
        let start = self.when.to_ms()?;
        let expiry = if self.fixed_end {
            self.until.to_ms()?
        } else {
            start + i64::from(self.days) * DAY + i64::from(self.hours) * HOUR
        };
        let preview = preview_hpc(start, expiry, &self.leads, now).map_err(|e| e.to_string())?;
        Ok((start, expiry, preview))
    }

    fn save(&self, desk: &mut Desk, now: i64) -> Result<(), String> {
        let book = &desk.data().reminders;
        let id = if let Some(original) = &self.original {
            let id = original.reminder.id.as_str();
            if book
                .get(id)
                .is_none_or(|r| Original::capture(r, book) != *original)
            {
                return Err("这条提醒有新变化。请返回提醒列表，核对最新计划后再编辑。".into());
            }
            Some(id)
        } else {
            None
        };
        if self.use_as_default
            && !self.fixed_end
            && self
                .original_preset
                .as_ref()
                .is_some_and(|p| p != &desk.data().hpc)
        {
            return Err("HPC 模板已更新。可取消保存为默认模板，或重新打开核对。".into());
        }
        if self.template == Template::Allocation {
            let (start, expiry, _) = self.preview(now)?;
            desk.update_at("desktop", now, |w| {
                w.reminders
                    .allocate_hpc(id, &self.title, start, expiry, &self.leads, now)
                    .map_err(|e| e.to_string())?;
                if self.use_as_default && !self.fixed_end {
                    w.hpc = HpcPreset {
                        days: self.days,
                        hours: self.hours,
                        leads: self.leads.clone(),
                    };
                }
                Ok(())
            })?;
        } else {
            let due = self.when.to_ms()?;
            if let Some(id) = id {
                desk.plan(|book| book.reschedule(id, &self.title, due, now))?;
            } else if self.template == Template::Queue {
                desk.plan(|book| book.queue_hpc(&self.title, due, now))?;
            } else {
                desk.add_once(&self.title, self.task.as_deref(), due, now)?;
            }
        }
        Ok(())
    }

    fn schedule(&mut self, ui: &mut Ui<'_>, desk: &Desk, now: i64) {
        let queue = self.template == Template::Queue;
        if queue {
            ui.text("只提醒查看队列，获批后再开始计算可用时长。")
                .muted()
                .text_sm();
        } else {
            let mut options = vec![(None, "独立提醒".to_string())];
            options.extend(
                desk.data()
                    .tasks
                    .todos
                    .iter()
                    .filter(|t| !t.deleted && !t.is_completed)
                    .map(|t| (Some(t.id.clone()), t.title.clone())),
            );
            if options.len() > 1 {
                ui.text("关联待办").font_medium();
                let previous = self.task.as_ref().and_then(|id| desk.data().tasks.get(id));
                if ui
                    .select(&mut self.task, &options)
                    .aria_label("关联待办")
                    .disabled(self.original.is_some())
                    .w_fill()
                    .changed()
                    && (self.title.trim().is_empty()
                        || previous.is_some_and(|t| t.title == self.title))
                {
                    self.title = self
                        .task
                        .as_ref()
                        .and_then(|id| desk.data().tasks.get(id))
                        .map(|t| t.title.clone())
                        .unwrap_or_default();
                }
            }
        }
        ui.text(if queue {
            "下次查看时间"
        } else {
            "提醒时间"
        })
        .font_medium();
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            for (s, d) in [
                ("10 分钟后", 10 * MINUTE),
                ("30 分钟后", 30 * MINUTE),
                ("1 小时后", HOUR),
            ] {
                if ui.button(s).outline().small().clicked() {
                    self.when = Moment::from_ms(now + d);
                }
            }
            if ui.button("明早 9 点").outline().small().clicked() {
                self.when = Moment {
                    date: Some(date_at(now).add_days(1)),
                    time: Time::new(9, 0),
                };
            }
        });
        ui.row().w_fill().gap(9).items_center().children(|ui| {
            date_time(ui, &mut self.when);
            if let Some(d) = self
                .task
                .as_deref()
                .and_then(|id| desk.data().tasks.get(id))
                .and_then(|t| t.deadline_ms)
                .filter(|&d| d > now)
            {
                if ui.button("用截止时间").small().outline().clicked() {
                    self.when = Moment::from_ms(d);
                }
            }
        });
    }

    fn allocation(&mut self, ui: &mut Ui<'_>, now: i64) {
        ui.text("实际开始时间").font_medium();
        ui.row().items_center().gap(8).w_fill().children(|ui| {
            date_time(ui, &mut self.when);
            if ui.button("现在").small().outline().clicked() {
                self.when = Moment::from_ms(now);
            }
        });
        if ui.segmented(&mut self.fixed_end).w_fill().children(|g| {
            g.item(false, "可用时长");
            g.item(true, "指定回收时间");
        }) && self.fixed_end
        {
            if let Ok(start) = self.when.to_ms() {
                self.until = Moment::from_ms(
                    start + i64::from(self.days) * DAY + i64::from(self.hours) * HOUR,
                );
            }
        }
        if self.fixed_end {
            ui.row().items_center().gap(8).w_fill().children(|ui| {
                date_time(ui, &mut self.until);
                if ui.button("续 7 天").small().outline().clicked() {
                    if let Ok(expiry) = self.until.to_ms() {
                        self.until = Moment::from_ms(expiry + 7 * DAY);
                    }
                }
            });
        } else {
            ui.row().items_center().gap(7).w_fill().children(|ui| {
                ui.number_input(&mut self.days, 0..=3650)
                    .w(68)
                    .aria_label("可用天数");
                ui.text("天");
                ui.number_input(&mut self.hours, 0..=23)
                    .w(54)
                    .aria_label("可用小时");
                ui.text("小时");
                ui.spacer();
                if ui.button("7 天").small().outline().clicked() {
                    self.days = 7;
                    self.hours = 0;
                }
            });
        }
        ui.text("提前多久提醒我").font_medium();
        ui.row().w_fill().items_center().gap(13).children(|ui| {
            for (lead, label) in LEADS {
                let mut enabled = self.leads.contains(&lead);
                if ui.checkbox(&mut enabled, label).changed() {
                    if enabled {
                        self.leads.push(lead);
                    } else {
                        self.leads.retain(|&l| l != lead);
                    }
                }
            }
        });
        if !self.fixed_end {
            ui.checkbox(&mut self.use_as_default, "保存为默认 HPC 模板");
        }
        match self.preview(now) {
            Ok((_, expiry, times)) => {
                let bg = mint(ui);
                let accent = ui.theme().accent;
                ui.column()
                    .w_fill()
                    .p(12)
                    .gap(6)
                    .rounded(10)
                    .bg(bg)
                    .children(|ui| {
                        ui.text(format!("回收  ·  {}", full(expiry)))
                            .text_color(accent)
                            .font_semibold();
                        for &time in &times {
                            let lead = LEADS
                                .iter()
                                .find(|l| l.0 == expiry - time)
                                .map(|l| l.1)
                                .unwrap_or_default();
                            ui.text(format!("{}   提前 {lead}", full(time))).text_sm();
                        }
                        if times.len() < self.leads.len() {
                            ui.text("已跳过开始前或已错过的时间。").muted().text_sm();
                        }
                    });
            }
            Err(e) => {
                ui.alert(&e).warning();
            }
        }
    }
}

#[derive(Default)]
pub(super) struct AlarmView {
    form: Option<Form>,
    interrupted: Vec<Form>,
    selected: Option<String>,
    confirm: Option<String>,
    history: bool,
    limit: usize,
}

impl AlarmView {
    pub(super) fn editing(&self) -> bool {
        self.form.is_some()
    }
    pub(super) fn interrupt(&mut self) {
        if let Some(form) = self.form.take() {
            self.interrupted.push(form);
        }
        self.browse();
    }
    fn browse(&mut self) {
        self.form = None;
        self.selected = None;
        self.confirm = None;
        self.history = false;
    }
}

impl Panel {
    pub(crate) fn show_occurrence(&mut self, id: String) {
        self.show_alarms();
        self.alarms.selected = Some(id);
    }

    pub(super) fn task_alarm(&mut self, t: &TodoRecord, now: i64) {
        self.alarms.interrupt();
        let mut form = Form::new(Template::Once, now);
        form.title.clone_from(&t.title);
        form.task = Some(t.id.clone());
        self.alarms.form = Some(form);
        self.page = Page::Alarms;
    }
}

enum Change {
    Ack(String),
    Snooze(String),
    End { id: String, release: bool },
}

impl Chime {
    pub(super) fn alarms_ui(&mut self, ui: &mut Ui<'_>, now: i64) {
        if self.panel.alarms.editing() {
            self.alarm_editor(ui, now);
            return;
        }
        let mut change = None;
        let w = self.desk.data();
        let book = &w.reminders;
        let mut due = book.unacknowledged();
        due.sort_by_key(|o| {
            std::cmp::Reverse((
                self.panel.alarms.selected.as_ref() == Some(&o.id),
                o.fired_at_ms,
                o.due_ms,
            ))
        });
        for o in due {
            let Some(r) = book.get(&o.reminder_id) else {
                continue;
            };
            let bg = warm(ui);
            let color = amber(ui);
            ui.key(&o.id, |ui| {
                ui.column()
                    .w_fill()
                    .bg(bg)
                    .rounded(13)
                    .p(14)
                    .gap(8)
                    .children(|ui| {
                        ui.text(format!("待处理  ·  {}", short(o.due_ms)))
                            .font_semibold()
                            .text_color(color)
                            .text_sm();
                        ui.text(&o.title).text_size(17).font_semibold();
                        let can_snooze =
                            if let ReminderKind::HpcAllocation { expires_at_ms, .. } = r.kind {
                                ui.text(format!("资源将在 {} 回收", full(expires_at_ms)))
                                    .text_sm();
                                now + 10 * MINUTE < expires_at_ms
                            } else {
                                true
                            };
                        ui.row().items_center().gap(8).w_fill().children(|ui| {
                            if ui.button("知道了").primary().small().clicked() {
                                change = Some(Change::Ack(o.id.clone()));
                            }
                            if can_snooze && ui.button("10 分钟后").outline().small().clicked() {
                                change = Some(Change::Snooze(o.id.clone()));
                            }
                            if let Some(id) = &r.todo_id {
                                if ui.button("查看待办").ghost().small().clicked() {
                                    self.panel.open_task(id);
                                }
                            }
                            if r.kind == ReminderKind::HpcQueue
                                && ui.button("已获批").outline().small().clicked()
                            {
                                self.panel.alarms.form =
                                    Some(Form::grant(r, book, now).preset(&w.hpc));
                            }
                        });
                    });
            });
        }
        let mut take = None;
        for (index, form) in self.panel.alarms.interrupted.iter().enumerate().rev() {
            ui.key(("draft", index), |ui| {
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    ui.text(format!(
                        "草稿  ·  {}",
                        if form.title.is_empty() {
                            "未命名提醒"
                        } else {
                            &form.title
                        }
                    ))
                    .muted()
                    .w_fill()
                    .truncate();
                    if ui.button("继续编辑").small().outline().clicked() {
                        take = Some((index, true));
                    }
                    if icon_button(ui, "放弃草稿", IconName::Close) {
                        take = Some((index, false));
                    }
                });
            });
        }
        if let Some((index, resume)) = take {
            let form = self.panel.alarms.interrupted.remove(index);
            if resume {
                self.panel.alarms.form = Some(form);
            }
        }
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            for (template, label) in [
                (Template::Once, "定时提醒"),
                (Template::Queue, "HPC 排队"),
                (Template::Allocation, "HPC 已获批"),
            ] {
                let b = ui.button(label).w_fill();
                let clicked = if template == Template::Once {
                    b.primary().icon(IconName::Plus).clicked()
                } else {
                    b.outline().clicked()
                };
                if clicked {
                    self.panel.alarms.form = Some(Form::new(template, now).preset(&w.hpc));
                }
            }
        });
        ui.row().w_fill().items_center().children(|ui| {
            section(
                ui,
                if self.panel.alarms.history {
                    "提醒历史"
                } else {
                    "提醒计划"
                },
            );
            ui.spacer();
            let name = if self.panel.alarms.history {
                "查看计划"
            } else {
                "查看历史"
            };
            if ui
                .button(name)
                .icon(IconName::History)
                .small()
                .ghost()
                .clicked()
            {
                self.panel.alarms.history = !self.panel.alarms.history;
                self.panel.alarms.limit = 30;
            }
        });
        if self.panel.alarms.history {
            self.alarm_history(ui);
        } else {
            let upcoming = book.upcoming();
            let mut active: Vec<_> = book
                .reminders
                .iter()
                .filter(|r| r.status == ReminderStatus::Active)
                .collect();
            active.sort_by_cached_key(|r| {
                upcoming
                    .iter()
                    .find(|o| o.reminder_id == r.id)
                    .map(|o| o.due_ms)
                    .unwrap_or(i64::MAX)
            });
            if active.is_empty() {
                ui.column()
                    .w_fill()
                    .gap(11)
                    .py(32)
                    .items_center()
                    .children(|ui| {
                        ui.icon(IconName::Bell).size(29);
                        ui.text("还没有提醒计划").font_semibold();
                        ui.text("定时提醒可以独立使用，也可以关联一件待办。")
                            .muted()
                            .text_sm();
                    });
            }
            for r in active {
                ui.key(&r.id, |ui| {
                    ui.card().p(14).w_fill().gap(9).children(|ui| {
                        let release = matches!(r.kind, ReminderKind::HpcAllocation { .. });
                        let kind = match r.kind {
                            ReminderKind::Once => "定时",
                            ReminderKind::HpcQueue => "排队中",
                            ReminderKind::HpcAllocation { .. } => "已获批",
                        };
                        ui.row().w_fill().items_center().gap(9).children(|ui| {
                            ui.badge(kind).primary();
                            ui.text(&r.title).font_semibold().w_fill();
                        });
                        if let Some(t) = r.todo_id.as_deref().and_then(|id| w.tasks.get(id)) {
                            if ui
                                .button("关联待办")
                                .small()
                                .icon_end(IconName::ChevronRight)
                                .ghost()
                                .tooltip(&t.title)
                                .clicked()
                            {
                                self.panel.open_task(&t.id);
                            }
                        }
                        if let ReminderKind::HpcAllocation {
                            start_ms,
                            expires_at_ms,
                            ..
                        } = r.kind
                        {
                            ui.text(format!(
                                "开始  ·  {}\n回收  ·  {}",
                                full(start_ms),
                                full(expires_at_ms)
                            ))
                            .text_sm()
                            .muted();
                        }
                        let times: Vec<_> = upcoming
                            .iter()
                            .filter(|o| o.reminder_id == r.id)
                            .map(|o| o.due_ms)
                            .collect();
                        if r.kind == ReminderKind::HpcQueue && times.is_empty() {
                            ui.text("获批后再开始倒计时").muted().text_sm();
                        }
                        for &ms in &times {
                            ui.row().items_center().gap(7).children(|ui| {
                                ui.icon(IconName::Clock).size(14);
                                ui.text(full(ms)).tabular_nums(true).text_sm();
                            });
                        }
                        if self.panel.alarms.confirm.as_ref() == Some(&r.id) {
                            ui.row().w_fill().gap(7).items_center().children(|ui| {
                                ui.text(if release {
                                    "提前释放并取消后续提醒？"
                                } else {
                                    "取消这条提醒？"
                                })
                                .w_fill();
                                if ui.button("返回").ghost().small().clicked() {
                                    self.panel.alarms.confirm = None;
                                }
                                if ui.button("确认").danger().small().clicked() {
                                    change = Some(Change::End {
                                        id: r.id.clone(),
                                        release,
                                    });
                                }
                            });
                        } else {
                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                if r.kind == ReminderKind::HpcQueue
                                    && ui.button("已获批").small().primary().clicked()
                                {
                                    self.panel.alarms.form =
                                        Some(Form::grant(r, book, now).preset(&w.hpc));
                                }
                                let edit = if release {
                                    "修改或续期"
                                } else if r.kind == ReminderKind::HpcQueue {
                                    "下次查看"
                                } else {
                                    "修改时间"
                                };
                                if ui.button(edit).small().outline().clicked() {
                                    self.panel.alarms.form = Some(Form::edit(r, book, now));
                                }
                                ui.spacer();
                                if ui
                                    .button(if release {
                                        "提前释放"
                                    } else {
                                        "取消提醒"
                                    })
                                    .small()
                                    .ghost()
                                    .clicked()
                                {
                                    self.panel.alarms.confirm = Some(r.id.clone());
                                }
                            });
                        }
                    });
                });
            }
        }
        if let Some(change) = change {
            let result = self.desk.plan(|book| match change {
                Change::Ack(id) => book.acknowledge(&id, now),
                Change::Snooze(id) => book.snooze(&id, now + 10 * MINUTE, now),
                Change::End { id, release: true } => book.release(&id, now),
                Change::End { id, release: false } => book.cancel(&id, now),
            });
            if self.panel.result(ui, result, "提醒状态已保存").is_some() {
                self.panel.alarms.confirm = None;
            }
        }
    }

    fn alarm_editor(&mut self, ui: &mut Ui<'_>, now: i64) {
        if ui
            .button("返回提醒")
            .ghost()
            .small()
            .icon(IconName::ArrowLeft)
            .clicked()
        {
            self.panel.alarms.browse();
            return;
        }
        let Some(form) = &mut self.panel.alarms.form else {
            return;
        };
        ui.text(match form.template {
            Template::Queue => "查看 HPC 排队进度",
            Template::Allocation => "HPC 资源回收提醒",
            Template::Once => "定时提醒",
        })
        .text_size(19)
        .font_bold();
        ui.card().p(16).w_fill().gap(12).children(|ui| {
            ui.text_input(&mut form.title)
                .w_fill()
                .aria_label("提醒名称")
                .placeholder("提醒我做什么？");
            if form.template == Template::Allocation {
                form.allocation(ui, now);
            } else {
                form.schedule(ui, &self.desk, now);
            }
        });
    }

    pub(super) fn submit_alarm(&mut self, ui: &mut Ui<'_>, now: i64) {
        if let Some(form) = &self.panel.alarms.form {
            let result = form.save(&mut self.desk, now);
            if self.panel.result(ui, result, "提醒计划已保存").is_some() {
                self.panel.alarms.browse();
            }
        }
    }

    fn alarm_history(&mut self, ui: &mut Ui<'_>) {
        let book = &self.desk.data().reminders;
        struct Row<'a> {
            title: &'a str,
            status: &'static str,
            planned: Option<i64>,
            at: i64,
        }
        let mut entries = Vec::new();
        for r in &book.reminders {
            let status = match r.status {
                ReminderStatus::Released => "已提前释放",
                ReminderStatus::Expired => "已到期回收",
                _ => continue,
            };
            if let Some(at) = r.ended_at_ms {
                entries.push(Row {
                    title: &r.title,
                    status,
                    planned: None,
                    at,
                });
            }
        }
        for o in &book.occurrences {
            let status = match o.status {
                OccurrenceStatus::Acknowledged => "已确认",
                OccurrenceStatus::Snoozed => "已延后",
                OccurrenceStatus::Missed => "已错过",
                OccurrenceStatus::Cancelled => "已撤销",
                _ => continue,
            };
            if let Some(at) = o.resolved_at_ms {
                entries.push(Row {
                    title: &o.title,
                    status,
                    planned: Some(o.due_ms),
                    at,
                });
            }
        }
        entries.sort_by_key(|o| std::cmp::Reverse(o.at));
        if entries.is_empty() {
            ui.text("还没有处理过的提醒。").muted();
        }
        for o in entries.iter().take(self.panel.alarms.limit) {
            ui.card().p(12).w_fill().gap(6).children(|ui| {
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.badge(o.status);
                    ui.text(o.title).font_semibold().line_clamp(2);
                });
                let times = match o.planned {
                    Some(plan) => format!("计划  ·  {}   处理  ·  {}", full(plan), full(o.at)),
                    None => format!("资源结束  ·  {}", full(o.at)),
                };
                ui.text(times).text_sm().muted();
            });
        }
        if entries.len() > self.panel.alarms.limit
            && ui.button("查看更多").outline().w_fill().clicked()
        {
            self.panel.alarms.limit += 30;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Profile;
    use chime_core::reminders::ReminderKind;

    #[test]
    fn a_cli_reschedule_must_survive_an_open_editor() {
        let now = 1_800_000_000_000;
        let temp = tempfile::tempdir().unwrap();
        let mut d = Profile::local(temp.path().to_owned()).open(now).unwrap();
        let id = d.add_once("下班", None, now + HOUR, now).unwrap();
        let mut f = Form::edit(
            d.data().reminders.get(&id).unwrap(),
            &d.data().reminders,
            now,
        );
        f.title = "下班前".into();
        d.plan(|book| book.reschedule(&id, "下班", now + 2 * HOUR, now + 1))
            .unwrap();
        assert!(f.save(&mut d, now + 2).is_err());
        assert_eq!(d.data().reminders.upcoming()[0].due_ms, now + 2 * HOUR);
    }

    #[test]
    fn queue_has_no_countdown_and_grant_previews_the_same_deadlines_it_saves() {
        let now = 1_800_000_000_000;
        let dir = tempfile::tempdir().unwrap();
        let mut desk = Profile::local(dir.path().into()).open(now).unwrap();
        let form = Form::new(Template::Queue, now);
        form.save(&mut desk, now).unwrap();
        let queue = &desk.data().reminders.reminders[0];
        assert!(matches!(queue.kind, ReminderKind::HpcQueue));
        let start = now + 2 * DAY;
        let mut grant = Form::grant(queue, &desk.data().reminders, start);
        let (begin, expiry, preview) = grant.preview(start).unwrap();
        assert_eq!(begin, start);
        assert_eq!(expiry - start, 7 * DAY);
        assert_eq!(preview, vec![expiry - DAY, expiry - 2 * HOUR]);
        grant.save(&mut desk, start).unwrap();
        assert_eq!(
            desk.data()
                .reminders
                .upcoming()
                .iter()
                .map(|o| o.due_ms)
                .collect::<Vec<_>>(),
            preview
        );
        let previous = &desk.data().reminders.reminders[0];
        grant = Form::edit(previous, &desk.data().reminders, start);
        grant.until = Moment::from_ms(expiry + 3 * HOUR);
        grant.save(&mut desk, start).unwrap();
        assert_eq!(
            desk.data().reminders.upcoming()[0].due_ms,
            expiry + 3 * HOUR - DAY
        );
        assert_eq!(desk.data().reminders.reminders.len(), 1);
    }
}
