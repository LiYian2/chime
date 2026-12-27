use super::*;
use crate::calendar::DAY;
use chime_core::{tasks::Progress, TodoRecord, TodoSource};
use std::collections::HashMap;

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    #[default]
    Overview,
    Detail,
    Edit,
    Progress,
    History,
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Edit {
    title: String,
    notes: String,
    deadline: Option<Moment>,
}
impl Edit {
    fn from_task(t: &TodoRecord) -> Self {
        Self {
            title: t.title.clone(),
            notes: t.notes.clone(),
            deadline: t.deadline_ms.map(Moment::from_ms),
        }
    }
    // Bring untouched controls up to date. Conflicting controls stay as typed
    // until the user explicitly resolves them.
    fn rebase(&mut self, base: &mut Self, latest: &Self) -> bool {
        let mut conflict = false;
        macro_rules! merge {
            ($field:ident) => {
                if self.$field == base.$field {
                    self.$field.clone_from(&latest.$field);
                }
                if self.$field == latest.$field {
                    base.$field.clone_from(&latest.$field);
                } else if latest.$field != base.$field {
                    conflict = true;
                }
            };
        }
        merge!(title);
        merge!(notes);
        merge!(deadline);
        conflict
    }
}
#[derive(Default)]
struct Draft {
    step: Option<String>,
    fields: Progress,
}
#[derive(Default)]
pub(super) struct TaskView {
    part: Part,
    current: String,
    new_title: String,
    edit: Edit,
    original: Edit,
    deleting: bool,
    step_name: String,
    renaming: Option<(String, String)>,
    removing: Option<String>,
    completed: bool,
    drafts: HashMap<String, Draft>,
    answers: HashMap<String, String>,
    history_count: usize,
}

impl TaskView {
    pub(super) fn save_action(&self) -> Option<(&'static str, &'static str)> {
        match self.part {
            Part::Edit if !self.deleting => Some(("标题为必填项", "保存修改")),
            Part::Progress => Some(("填写任意一项即可", "保存进度")),
            _ => None,
        }
    }
    pub(super) fn key(&self) -> impl std::hash::Hash + 'static {
        (self.part, self.current.clone())
    }
    fn select(&mut self, id: &str) {
        if id != self.current {
            self.step_name.clear();
            self.current = id.into();
        }
        self.part = Part::Detail;
        self.deleting = false;
        self.renaming = None;
        self.removing = None;
        self.history_count = 30;
    }
    fn edit(&mut self, t: &TodoRecord) {
        self.part = Part::Edit;
        self.deleting = false;
        self.edit = Edit::from_task(t);
        self.original = self.edit.clone();
    }
}

impl Panel {
    pub(super) fn open_task(&mut self, id: &str) {
        self.tasks.select(id);
        self.page = Page::Tasks;
    }
}

fn step_counts(t: &TodoRecord) -> (usize, usize) {
    t.steps
        .iter()
        .filter(|s| !s.deleted)
        .fold((0, 0), |(done, n), s| {
            (done + usize::from(s.is_done), n + 1)
        })
}
fn deadline(ui: &mut Ui<'_>, ms: i64, now: i64, completed: bool) {
    let late = ms < now && !completed;
    let color = if late {
        ui.theme().danger
    } else {
        ui.theme().muted_foreground
    };
    let suffix = if late { "已逾期" } else { "截止" };
    ui.text(format!("{} {suffix}", short(ms)))
        .text_sm()
        .text_color(color);
}
impl Chime {
    pub(super) fn tasks_ui(&mut self, ui: &mut Ui<'_>, now: i64) {
        let part = self.panel.tasks.part;
        if part == Part::Overview {
            self.overview(ui, now);
            return;
        }
        let Some(t) = self
            .desk
            .data()
            .tasks
            .get(&self.panel.tasks.current)
            .cloned()
        else {
            self.panel.tasks.part = Part::Overview;
            ui.request_repaint();
            return;
        };
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            let back = if part == Part::Detail {
                "全部待办"
            } else {
                "返回待办"
            };
            if ui
                .button(back)
                .icon(IconName::ArrowLeft)
                .ghost()
                .small()
                .clicked()
            {
                self.panel.tasks.part = if part == Part::Detail {
                    Part::Overview
                } else {
                    Part::Detail
                };
            }
            ui.spacer();
            if part == Part::Detail {
                if !t.is_completed
                    && ui
                        .button("加提醒")
                        .icon(IconName::Bell)
                        .outline()
                        .small()
                        .clicked()
                {
                    self.panel.task_alarm(&t, now);
                }
                if ui
                    .button("编辑")
                    .icon(IconName::Edit)
                    .small()
                    .outline()
                    .clicked()
                {
                    self.panel.tasks.edit(&t);
                }
            }
        });
        match part {
            Part::Detail => self.task_detail(ui, &t, now),
            Part::Progress => self.write_progress(ui, &t, now),
            Part::Edit => self.edit_task(ui, &t, now),
            Part::History => {
                ui.title(&t.title);
                self.task_history(ui, &t.id, true);
            }
            Part::Overview => {}
        }
    }

    fn overview(&mut self, ui: &mut Ui<'_>, now: i64) {
        let theme = ui.theme();
        let w = self.desk.data();
        if let Some(t) = w.continue_task() {
            let id = t.id.clone();
            let mut launch = false;
            let resume = w.tasks.resume(&t.id);
            let questions = w.tasks.open_questions(&t.id);
            let bg = mint(ui);
            let (_, hit) = ui
                .column()
                .w_fill()
                .p(16)
                .gap(8)
                .rounded(14)
                .bg(bg)
                .hover(|s| s.border(1, theme.accent))
                .children_with_response(|ui| {
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        ui.icon(IconName::Bookmark)
                            .size(15)
                            .text_color(theme.accent);
                        ui.text("接着上次")
                            .text_color(theme.accent)
                            .font_semibold()
                            .text_sm();
                        ui.spacer();
                        if let Some(p) = resume.position {
                            ui.text(p)
                                .font_semibold()
                                .text_color(theme.accent)
                                .truncate();
                        }
                    });
                    ui.text(&t.title).text_size(19).font_bold().line_clamp(2);
                    if let Some(next) = resume.next_action {
                        ui.text(format!("下一步  ·  {next}")).line_clamp(2);
                    } else if let Some(note) = resume.note {
                        ui.text(note).line_clamp(2);
                    } else if let Some(step) = t.steps.iter().find(|s| !s.deleted && !s.is_done) {
                        ui.text(format!("下一步  ·  {}", step.title)).line_clamp(2);
                    }
                    if let Some(q) = questions.first().and_then(|e| e.question()) {
                        ui.text(format!("待解  ·  {q}"))
                            .text_sm()
                            .muted()
                            .line_clamp(2);
                    }
                    ui.row().w_fill().items_center().gap(12).children(|ui| {
                        let (done, total) = step_counts(t);
                        if total > 0 {
                            ui.progress(done as f64 / total as f64).w(94);
                            ui.text(format!("{done} / {total} 步")).text_sm().muted();
                        }
                        ui.spacer();
                        if self.bookmarks.has(&t.id) {
                            if ui.button("看待办").outline().small().clicked() {
                                self.panel.open_task(&t.id);
                            }
                            launch = ui
                                .button("接着干")
                                .icon(IconName::Bookmark)
                                .primary()
                                .small()
                                .clicked();
                        } else if ui
                            .button("继续")
                            .icon_end(IconName::ArrowRight)
                            .primary()
                            .small()
                            .clicked()
                        {
                            self.panel.open_task(&t.id);
                        }
                    });
                });
            if launch {
                self.open_bookmark(ui, &id);
            } else if clicked(ui, hit) {
                self.panel.open_task(&id)
            }
        }

        let submitted = ui.row().w_fill().items_center().gap(9).children(|ui| {
            let enter = ui
                .text_input(&mut self.panel.tasks.new_title)
                .placeholder("添加一件要做的事")
                .aria_label("新待办")
                .w_fill()
                .submitted();
            ui.button("添加")
                .icon(IconName::Plus)
                .primary()
                .disabled(self.panel.tasks.new_title.trim().is_empty())
                .clicked()
                || enter
        });
        if submitted {
            let result = self.desk.save(now, |w, at| {
                Ok(w.tasks.create(&self.panel.tasks.new_title, at)?)
            });
            if let Some(id) = self.panel.result(ui, result, "已添加待办") {
                self.panel.tasks.new_title.clear();
                self.panel.open_task(&id);
            }
        }
        let w = self.desk.data();
        let (mut active, inbox): (Vec<_>, Vec<_>) = w
            .tasks
            .todos
            .iter()
            .filter(|t| !t.deleted && !t.is_completed)
            .partition(|t| t.source != TodoSource::Inbox);
        active.sort_by_key(|t| {
            (
                t.deadline_ms.unwrap_or(i64::MAX),
                std::cmp::Reverse(t.updated_at_ms),
            )
        });
        let done: Vec<_> = w
            .tasks
            .todos
            .iter()
            .filter(|t| !t.deleted && t.is_completed)
            .collect();
        let mut changed = None;
        if !inbox.is_empty() {
            section(ui, &format!("收件箱  ·  {}", inbox.len()));
            self.panel.task_rows(ui, &inbox, now, &mut changed);
        }
        if active.is_empty() && inbox.is_empty() {
            ui.column()
                .items_center()
                .w_fill()
                .gap(9)
                .py(32)
                .children(|ui| {
                    ui.image(&self.bitmap).size(92, 92).alt("Chime");
                    ui.text(if done.is_empty() {
                        "今天想做什么？"
                    } else {
                        "今天的待办都完成了"
                    })
                    .text_size(18)
                    .font_semibold();
                    ui.text("写下标题，按回车。之后可以加步骤、记进度。")
                        .muted()
                        .text_sm();
                });
        } else if !active.is_empty() {
            section(ui, &format!("进行中  ·  {}", active.len()));
            self.panel.task_rows(ui, &active, now, &mut changed);
        }
        if !done.is_empty() {
            let icon = if self.panel.tasks.completed {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            if ui
                .button(format!("已完成  ·  {}", done.len()))
                .icon(icon)
                .ghost()
                .small()
                .clicked()
            {
                self.panel.tasks.completed = !self.panel.tasks.completed;
            }
            if self.panel.tasks.completed {
                self.panel.task_rows(ui, &done, now, &mut changed);
            }
        }
        if let Some((id, done)) = changed {
            let result = self.desk.complete(&id, done, now);
            self.panel.result(
                ui,
                result,
                if done {
                    "已完成，已取消关联提醒"
                } else {
                    "已恢复待办"
                },
            );
        }
    }
}

impl Panel {
    fn task_rows(
        &mut self,
        ui: &mut Ui<'_>,
        tasks: &[&TodoRecord],
        now: i64,
        change: &mut Option<(String, bool)>,
    ) {
        ui.card().w_fill().p(0).gap(0).children(|ui| {
            for (index, t) in tasks.iter().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                let theme = ui.theme();
                ui.key(&t.id, |ui| {
                    let (_, hit) = ui
                        .row()
                        .w_fill()
                        .items_center()
                        .p(12)
                        .gap(10)
                        .hover(|s| s.bg(theme.muted))
                        .rounded(8)
                        .children_with_response(|ui| {
                            let mut done = t.is_completed;
                            if ui
                                .checkbox(&mut done, "")
                                .aria_label(format!("完成 {}", t.title))
                                .changed()
                            {
                                *change = Some((t.id.clone(), done));
                            }
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(&t.title).font_medium().line_clamp(2);
                                if let Some(ms) = t.deadline_ms {
                                    deadline(ui, ms, now, done)
                                }
                            });
                            let (complete, total) = step_counts(t);
                            if total > 0 {
                                ui.text(format!("{complete}/{total}")).muted().text_sm();
                            }
                            if icon_button(ui, "打开待办", IconName::ChevronRight) {
                                self.open_task(&t.id);
                            }
                        });
                    if clicked(ui, hit) {
                        self.open_task(&t.id);
                    }
                });
            }
        });
    }
}

impl Chime {
    fn task_detail(&mut self, ui: &mut Ui<'_>, t: &TodoRecord, now: i64) {
        if t.source == TodoSource::Inbox && !t.is_completed {
            ui.row().items_center().w_fill().gap(10).children(|ui| {
                ui.badge("收件箱");
                ui.spacer();
                if ui.button("移到进行中").small().outline().clicked() {
                    let result = self
                        .desk
                        .save(now, |w, at| Ok(w.tasks.file_inbox(&t.id, at)?));
                    self.panel.result(ui, result, "已移到进行中");
                }
            });
        }
        ui.column().w_fill().gap(8).children(|ui| {
            ui.row().items_center().w_fill().gap(10).children(|ui| {
                let mut done = t.is_completed;
                if ui.checkbox(&mut done, "").aria_label("完成待办").changed() {
                    let r = self.desk.complete(&t.id, done, now);
                    self.panel.result(
                        ui,
                        r,
                        if done {
                            "已完成，已取消关联提醒"
                        } else {
                            "已恢复待办"
                        },
                    );
                }
                ui.text(&t.title).text_size(20).font_bold().w_fill();
                if t.is_completed {
                    ui.badge("已完成").success();
                }
            });
            if !t.notes.is_empty() {
                ui.text(&t.notes).muted().selectable();
            }
            if let Some(d) = t.deadline_ms {
                deadline(ui, d, now, t.is_completed);
            }
            let alarms = &self.desk.data().reminders;
            for o in alarms.upcoming().into_iter().filter(|o| {
                alarms
                    .get(&o.reminder_id)
                    .is_some_and(|r| r.todo_id.as_deref() == Some(&t.id))
            }) {
                if ui
                    .button(format!("{} 提醒", short(o.due_ms)))
                    .icon(IconName::Bell)
                    .ghost()
                    .small()
                    .clicked()
                {
                    self.panel.show_alarms();
                }
            }
        });
        self.bookmark_row(ui, &t.id);
        let book = &self.desk.data().tasks;
        let latest = book.resume(&t.id);
        let bg = mint(ui);
        let accent = ui.theme().accent;
        ui.column()
            .bg(bg)
            .rounded(12)
            .w_fill()
            .gap(6)
            .p(14)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(10).children(|ui| {
                    ui.text(latest.position.unwrap_or("当前进度"))
                        .text_color(accent)
                        .font_semibold()
                        .w_fill()
                        .line_clamp(3);
                    if ui
                        .button("记进度")
                        .icon(IconName::Plus)
                        .primary()
                        .small()
                        .clicked()
                    {
                        self.panel.tasks.part = Part::Progress;
                    }
                });
                if let Some(s) = latest.next_action {
                    ui.text(format!("下一步  ·  {s}")).selectable();
                }
                if let Some(s) = latest.note {
                    ui.text(s).muted().line_clamp(3).selectable();
                }
                if latest == Default::default() {
                    ui.text("记下停在哪里，下次打开就能接着做。")
                        .text_sm()
                        .muted();
                }
            });
        self.questions(ui, &t.id, now);
        self.steps(ui, t, now);
        self.task_history(ui, &t.id, false);
    }

    fn questions(&mut self, ui: &mut Ui<'_>, id: &str, now: i64) {
        let questions = self.desk.data().tasks.open_questions(id);
        if questions.is_empty() {
            return;
        }
        let mut save = None;
        let bg = warm(ui);
        let text = amber(ui);
        ui.column()
            .w_fill()
            .bg(bg)
            .rounded(12)
            .p(14)
            .gap(9)
            .children(|ui| {
                ui.text(format!("待解决  ·  {}", questions.len()))
                    .text_color(text)
                    .font_semibold();
                for q in questions {
                    ui.key(&q.id, |ui| {
                        ui.text(q.question().unwrap_or_default()).selectable();
                        let answer = self.panel.tasks.answers.entry(q.id.clone()).or_default();
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            let send = ui
                                .text_input(answer)
                                .w_fill()
                                .placeholder("补一句答案")
                                .aria_label("问题答案")
                                .submitted();
                            if ui
                                .button("已解决")
                                .outline()
                                .disabled(answer.trim().is_empty())
                                .clicked()
                                || send
                            {
                                save = Some((q.id.clone(), answer.clone()));
                            }
                        });
                    });
                }
            });
        if let Some((qid, answer)) = save {
            let result = self
                .desk
                .save(now, |w, at| Ok(w.tasks.answer(id, &qid, &answer, at)?));
            if self.panel.result(ui, result, "已保存答案").is_some() {
                self.panel.tasks.answers.remove(&qid);
            }
        }
    }

    fn steps(&mut self, ui: &mut Ui<'_>, t: &TodoRecord, now: i64) {
        let (done, n) = step_counts(t);
        ui.card().p(14).gap(9).w_fill().children(|ui| {
            ui.row().w_fill().gap(12).items_center().children(|ui| {
                section(ui, "步骤");
                if n > 0 {
                    ui.text(format!("{done} / {n}")).muted().text_sm();
                    ui.spacer();
                    ui.progress(done as f64 / n as f64).w(92);
                }
            });
            for s in t.steps.iter().filter(|s| !s.deleted) {
                ui.key(&s.id, |ui| {
                    ui.row().items_center().w_fill().gap(7).children(|ui| {
                        if let Some((_, title)) = self
                            .panel
                            .tasks
                            .renaming
                            .as_mut()
                            .filter(|(id, _)| id == &s.id)
                        {
                            let enter = ui
                                .text_input(title)
                                .w_fill()
                                .aria_label("步骤名称")
                                .submitted();
                            if ui.button("保存").primary().small().clicked() || enter {
                                let r = self.desk.save(now, |w, at| {
                                    Ok(w.tasks.rename_step(&t.id, &s.id, title, at)?)
                                });
                                if self.panel.result(ui, r, "步骤已更新").is_some() {
                                    self.panel.tasks.renaming = None;
                                }
                            }
                            if icon_button(ui, "取消编辑", IconName::Close) {
                                self.panel.tasks.renaming = None;
                            }
                        } else if self.panel.tasks.removing.as_ref() == Some(&s.id) {
                            ui.text(format!("移除「{}」？", s.title))
                                .w_fill()
                                .truncate();
                            if ui.button("取消").small().ghost().clicked() {
                                self.panel.tasks.removing = None;
                            }
                            if ui.button("移除").small().danger().clicked() {
                                let r = self.desk.save(now, |w, at| {
                                    Ok(w.tasks.remove_step(&t.id, &s.id, at)?)
                                });
                                if self
                                    .panel
                                    .result(ui, r, "已移除步骤，历史记录保留")
                                    .is_some()
                                {
                                    self.panel.tasks.removing = None;
                                    if let Some(d) = self.panel.tasks.drafts.get_mut(&t.id) {
                                        if d.step.as_ref() == Some(&s.id) {
                                            d.step = None
                                        }
                                    }
                                }
                            }
                        } else {
                            let mut checked = s.is_done;
                            if ui
                                .checkbox(&mut checked, "")
                                .aria_label(format!("勾选 {}", s.title))
                                .changed()
                            {
                                let r = self.desk.save(now, |w, at| {
                                    Ok(w.tasks.set_step_done(&t.id, &s.id, checked, at)?)
                                });
                                self.panel.result(ui, r, "已写入当天记录");
                            }
                            let color = if s.is_done {
                                ui.theme().muted_foreground
                            } else {
                                ui.theme().foreground
                            };
                            ui.text(&s.title).w_fill().text_color(color);
                            if icon_button(ui, "给这一步记进度", IconName::MessageSquare) {
                                self.panel
                                    .tasks
                                    .drafts
                                    .entry(t.id.clone())
                                    .or_default()
                                    .step = Some(s.id.clone());
                                self.panel.tasks.part = Part::Progress;
                            }
                            if icon_button(ui, "修改步骤", IconName::Edit) {
                                self.panel.tasks.renaming = Some((s.id.clone(), s.title.clone()));
                            }
                            if icon_button(ui, "移除步骤", IconName::Trash) {
                                self.panel.tasks.removing = Some(s.id.clone());
                            }
                        }
                    });
                });
            }
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                let title = &mut self.panel.tasks.step_name;
                let enter = ui
                    .text_input(title)
                    .aria_label("新步骤")
                    .w_fill()
                    .placeholder("下一小步要做什么？")
                    .submitted();
                if ui
                    .button("加步骤")
                    .icon(IconName::Plus)
                    .outline()
                    .disabled(title.trim().is_empty())
                    .clicked()
                    || enter
                {
                    let r = self
                        .desk
                        .save(now, |w, at| Ok(w.tasks.add_step(&t.id, title, at)?));
                    if self.panel.result(ui, r, "已添加步骤").is_some() {
                        self.panel.tasks.step_name.clear();
                    }
                }
            });
        });
    }

    fn write_progress(&mut self, ui: &mut Ui<'_>, t: &TodoRecord, now: i64) {
        ui.row().w_fill().gap(12).items_center().children(|ui| {
            ui.text("记进度").text_size(20).font_bold();
            ui.text(&t.title).muted().w_fill().truncate();
        });
        let draft = self.panel.tasks.drafts.entry(t.id.clone()).or_default();
        let mut options = vec![(None, "整项待办".to_string())];
        options.extend(
            t.steps
                .iter()
                .filter(|s| !s.deleted)
                .map(|s| (Some(s.id.clone()), s.title.clone())),
        );
        let mut save = false;
        ui.card().w_fill().p(16).gap(10).children(|ui| {
            if options.len() > 1 {
                ui.select(&mut draft.step, &options)
                    .w_fill()
                    .aria_label("关联步骤");
            }
            let p = &mut draft.fields;
            let previous = self.desk.data().tasks.resume(&t.id).position;
            let hint = previous
                .map(|s| format!("上次  ·  {s}"))
                .unwrap_or_else(|| "例如第 12 页、实验 3".to_string());
            ui.text("停在哪里").font_medium();
            save |= ui
                .text_input(&mut p.position)
                .w_fill()
                .placeholder(&hint)
                .aria_label("停在哪里")
                .submitted();
            ui.text("下一步").font_medium();
            save |= ui
                .text_input(&mut p.next_action)
                .w_fill()
                .placeholder("下次从这里继续")
                .aria_label("下一步")
                .submitted();
            ui.text("待解决的问题").font_medium();
            save |= ui
                .text_input(&mut p.question)
                .w_fill()
                .placeholder("之后可以补上答案")
                .aria_label("待解决的问题")
                .submitted();
            ui.text("这次做了什么").font_medium();
            ui.textarea(&mut p.note)
                .w_fill()
                .h(75)
                .placeholder("结论、摘记或其他进展")
                .aria_label("进展备注");
        });
        if save {
            self.submit_task_form(ui, now);
        }
    }

    pub(super) fn submit_task_form(&mut self, ui: &mut Ui<'_>, now: i64) {
        let id = self.panel.tasks.current.clone();
        let (result, message) = match self.panel.tasks.part {
            Part::Progress => {
                let draft = self.panel.tasks.drafts.entry(id.clone()).or_default();
                let r = self.desk.save(now, |w, at| {
                    w.tasks
                        .record(&id, draft.step.as_deref(), draft.fields.clone(), at)?;
                    Ok(())
                });
                (r, "进度已写入当天记录")
            }
            Part::Edit => {
                let edit = &self.panel.tasks.edit;
                let base = &self.panel.tasks.original;
                let r = self.desk.save(now, |w, at| {
                    let task = w.tasks.get(&id).ok_or("待办已被删除")?;
                    let mut draft = edit.clone();
                    if draft.rebase(&mut base.clone(), &Edit::from_task(task)) {
                        return Err("另一台设备也改了相同内容，请先选择保留的版本。".into());
                    }
                    let deadline = if draft.deadline == task.deadline_ms.map(Moment::from_ms) {
                        task.deadline_ms
                    } else {
                        draft.deadline.map(Moment::to_ms).transpose()?
                    };
                    Ok(w.tasks
                        .edit(&id, &draft.title, &draft.notes, deadline, at)?)
                });
                (r, "待办已更新")
            }
            _ => return,
        };
        if self.panel.result(ui, result, message).is_some() {
            if self.panel.tasks.part == Part::Progress {
                self.panel.tasks.drafts.remove(&id);
            }
            self.panel.tasks.part = Part::Detail;
        }
    }

    fn edit_task(&mut self, ui: &mut Ui<'_>, t: &TodoRecord, now: i64) {
        ui.title("编辑待办");
        let latest = Edit::from_task(t);
        let edit = &mut self.panel.tasks.edit;
        let base = &mut self.panel.tasks.original;
        if edit.rebase(base, &latest) {
            ui.card().w_fill().gap(7).p(12).children(|ui| {
                ui.text("另一台设备也修改了相同字段").font_semibold();
                if base.title != latest.title {
                    ui.text(format!("新标题  ·  {}", latest.title)).text_sm();
                }
                if base.notes != latest.notes {
                    ui.text(format!("新说明  ·  {}", latest.notes))
                        .text_sm()
                        .selectable();
                }
                if base.deadline != latest.deadline {
                    ui.text(format!(
                        "新截止时间  ·  {}",
                        t.deadline_ms
                            .map(crate::calendar::full)
                            .unwrap_or_else(|| "未设置".into())
                    ))
                    .text_sm();
                }
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    if ui.button("采用对端修改").small().outline().clicked() {
                        if base.title != latest.title {
                            edit.title.clone_from(&latest.title);
                        }
                        if base.notes != latest.notes {
                            edit.notes.clone_from(&latest.notes);
                        }
                        if base.deadline != latest.deadline {
                            edit.deadline = latest.deadline;
                        }
                        *base = latest.clone();
                        self.panel.error = None;
                    }
                    if ui.button("保留我的修改").small().outline().clicked() {
                        *base = latest.clone();
                        self.panel.error = None;
                    }
                });
            });
        }
        ui.card().w_fill().p(16).gap(12).children(|ui| {
            ui.text("标题").font_medium();
            ui.text_input(&mut edit.title)
                .aria_label("待办标题")
                .w_fill();
            ui.text("目标与说明").font_medium();
            ui.textarea(&mut edit.notes)
                .aria_label("目标与说明")
                .w_fill()
                .h(88)
                .placeholder("怎样算完成？");
            let mut deadline = edit.deadline.is_some();
            if ui.switch(&mut deadline, "设置截止时间").changed() {
                edit.deadline = deadline.then(|| Moment::from_ms(now + DAY));
            }
            if let Some(at) = &mut edit.deadline {
                ui.row()
                    .w_fill()
                    .gap(8)
                    .items_center()
                    .children(|ui| date_time(ui, at));
                ui.text("需要到时通知，可在待办详情选择「加提醒」。")
                    .text_sm()
                    .muted();
            }
        });
        if self.panel.tasks.deleting {
            ui.card().p(14).w_fill().gap(10).children(|ui| {
                ui.text("删除待办并取消关联提醒？每天的进展记录会保留。");
                ui.row().gap(8).children(|ui| {
                    if ui.button("取消").outline().clicked() {
                        self.panel.tasks.deleting = false;
                    }
                    if ui.button("确认删除").danger().clicked() {
                        let r = self.desk.delete(&t.id, now);
                        if self.panel.result(ui, r, "已删除待办").is_some() {
                            self.panel.tasks.drafts.remove(&t.id);
                            self.panel.tasks.part = Part::Overview;
                        }
                    }
                });
            });
        } else if ui
            .button("删除待办")
            .icon(IconName::Trash)
            .ghost()
            .small()
            .clicked()
        {
            self.panel.tasks.deleting = true;
        }
    }

    fn task_history(&mut self, ui: &mut Ui<'_>, id: &str, all: bool) {
        let book = &self.desk.data().tasks;
        let count = if all {
            self.panel.tasks.history_count
        } else {
            3
        };
        let entries: Vec<_> = book.for_task(id).take(count + 1).collect();
        if entries.is_empty() {
            return;
        }
        ui.row().items_center().w_fill().children(|ui| {
            section(ui, if all { "全部进展" } else { "最近进展" });
            ui.spacer();
            if !all
                && ui
                    .button("查看全部")
                    .small()
                    .ghost()
                    .icon_end(IconName::ChevronRight)
                    .clicked()
            {
                self.panel.tasks.part = Part::History
            }
        });
        for e in entries.iter().take(count) {
            super::journal::entry(ui, book, e, false);
        }
        if all && entries.len() > count && ui.button("查看更早的记录").outline().w_fill().clicked()
        {
            self.panel.tasks.history_count += 30;
        }
    }
}
