//! Local tasks and their progress log. Timestamps come from the caller so
//! historical entries keep their original calendar day when the user travels.
use crate::{TodoPriority, TodoRecord, TodoSource, TodoStepRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

type TaskResult<T> = Result<T, &'static str>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStamp {
    pub at_ms: i64,
    /// Local YYYY-MM-DD at the time of the action.
    pub day: String,
    /// Seconds east of UTC.
    pub offset_seconds: i32,
    pub device_id: String,
}

impl TaskStamp {
    fn validate(&self) -> TaskResult<()> {
        if self.day.trim().is_empty() || self.offset_seconds.unsigned_abs() >= 86_400 {
            return Err("记录的本地时间无效");
        }
        if self.device_id.trim().is_empty() {
            return Err("缺少设备标识");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskBook {
    pub todos: Vec<TodoRecord>,
    /// Chronological, with insertion order breaking ties in the same millisecond.
    pub entries: Vec<JournalEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub id: String,
    pub todo_id: String,
    pub todo_title: String,
    pub step_id: Option<String>,
    pub step_title: Option<String>,
    pub stamp: TaskStamp,
    pub kind: Activity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    TodoCompleted(bool),
    StepCompleted(bool),
    Progress(Progress),
    Answer { question_id: String, answer: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub position: String,
    pub next_action: String,
    pub question: String,
    pub note: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resume<'a> {
    pub position: Option<&'a str>,
    pub next_action: Option<&'a str>,
    pub note: Option<&'a str>,
}

impl JournalEntry {
    pub fn question(&self) -> Option<&str> {
        match &self.kind {
            Activity::Progress(p) if !p.question.is_empty() => Some(&p.question),
            _ => None,
        }
    }

    fn new(
        todo: &TodoRecord,
        step: Option<&TodoStepRecord>,
        stamp: &TaskStamp,
        kind: Activity,
    ) -> Self {
        Self {
            id: new_id(),
            todo_id: todo.id.clone(),
            todo_title: todo.title.clone(),
            step_id: step.map(|s| s.id.clone()),
            step_title: step.map(|s| s.title.clone()),
            stamp: stamp.clone(),
            kind,
        }
    }
}

fn new_id() -> String {
    Uuid::new_v4().to_string()
}

fn title(text: &str) -> TaskResult<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("请填写标题");
    }
    Ok(text.to_owned())
}

fn touch(todo: &mut TodoRecord, stamp: &TaskStamp) {
    todo.updated_at_ms = stamp.at_ms;
    todo.updated_by.clone_from(&stamp.device_id);
}

fn step_index(todo: &TodoRecord, step_id: &str) -> TaskResult<usize> {
    todo.steps
        .iter()
        .position(|s| s.id == step_id && !s.deleted)
        .ok_or("步骤不存在或已删除")
}

fn touch_step(step: &mut TodoStepRecord, stamp: &TaskStamp) {
    step.updated_at_ms = stamp.at_ms;
    step.updated_by.clone_from(&stamp.device_id);
}

impl TaskBook {
    pub(crate) fn log(&mut self, entry: JournalEntry) {
        let at = self
            .entries
            .partition_point(|e| e.stamp.at_ms <= entry.stamp.at_ms);
        self.entries.insert(at, entry);
    }

    /// Newest first, including the history of deleted tasks.
    pub fn for_task<'a, 'b>(
        &'a self,
        id: &'b str,
    ) -> impl Iterator<Item = &'a JournalEntry> + use<'a, 'b> {
        self.entries
            .iter()
            .rev()
            .filter(move |entry| entry.todo_id == id)
    }

    /// Newest first, grouped by each entry's original local date.
    pub fn for_day<'a, 'b>(
        &'a self,
        day: &'b str,
    ) -> impl Iterator<Item = &'a JournalEntry> + use<'a, 'b> {
        self.entries
            .iter()
            .rev()
            .filter(move |entry| entry.stamp.day == day)
    }

    pub fn get(&self, id: &str) -> Option<&TodoRecord> {
        self.todos.iter().find(|t| t.id == id && !t.deleted)
    }

    fn task_mut(&mut self, id: &str, stamp: &TaskStamp) -> TaskResult<&mut TodoRecord> {
        stamp.validate()?;
        self.todos
            .iter_mut()
            .find(|t| t.id == id && !t.deleted)
            .ok_or("待办不存在或已删除")
    }

    pub fn create(&mut self, name: &str, stamp: &TaskStamp) -> TaskResult<String> {
        self.insert(title(name)?, TodoSource::Manual, stamp)
    }

    pub fn capture(&mut self, line: &str, stamp: &TaskStamp) -> TaskResult<String> {
        if line.trim().is_empty() || line.chars().any(char::is_control) {
            return Err("请填写一行内容");
        }
        self.insert(line.to_owned(), TodoSource::Inbox, stamp)
    }

    pub fn file_inbox(&mut self, id: &str, stamp: &TaskStamp) -> TaskResult<()> {
        let t = self.task_mut(id, stamp)?;
        if t.source != TodoSource::Inbox {
            return Err("这条速记已经移出收件箱");
        }
        t.source = TodoSource::Manual;
        touch(t, stamp);
        Ok(())
    }

    fn insert(
        &mut self,
        title: String,
        source: TodoSource,
        stamp: &TaskStamp,
    ) -> TaskResult<String> {
        stamp.validate()?;
        let id = new_id();
        self.todos.insert(
            0,
            TodoRecord {
                id: id.clone(),
                title,
                notes: String::new(),
                deadline_ms: None,
                remind_at_ms: None,
                priority: TodoPriority::Normal,
                is_pinned: false,
                is_completed: false,
                snoozed_count: 0,
                source,
                linked_alert_id: None,
                steps: Vec::new(),
                updated_at_ms: stamp.at_ms,
                updated_by: stamp.device_id.clone(),
                deleted: false,
            },
        );
        Ok(id)
    }

    pub fn edit(
        &mut self,
        id: &str,
        name: &str,
        notes: &str,
        deadline_ms: Option<i64>,
        stamp: &TaskStamp,
    ) -> TaskResult<()> {
        let todo = self.task_mut(id, stamp)?;
        todo.title = title(name)?;
        todo.notes = notes.trim().to_owned();
        todo.deadline_ms = deadline_ms;
        touch(todo, stamp);
        Ok(())
    }

    pub fn delete(&mut self, id: &str, stamp: &TaskStamp) -> TaskResult<()> {
        let todo = self.task_mut(id, stamp)?;
        todo.deleted = true;
        touch(todo, stamp);
        Ok(())
    }

    pub fn set_completed(&mut self, id: &str, done: bool, stamp: &TaskStamp) -> TaskResult<()> {
        let todo = self.task_mut(id, stamp)?;
        if todo.is_completed != done {
            todo.is_completed = done;
            touch(todo, stamp);
            let entry = JournalEntry::new(todo, None, stamp, Activity::TodoCompleted(done));
            self.log(entry);
        }
        Ok(())
    }

    pub fn add_step(&mut self, id: &str, name: &str, stamp: &TaskStamp) -> TaskResult<String> {
        let todo = self.task_mut(id, stamp)?;
        let step_id = new_id();
        todo.steps.push(TodoStepRecord {
            id: step_id.clone(),
            title: title(name)?,
            is_done: false,
            note: String::new(),
            updated_at_ms: stamp.at_ms,
            updated_by: stamp.device_id.clone(),
            deleted: false,
        });
        Ok(step_id)
    }

    pub fn rename_step(
        &mut self,
        id: &str,
        step_id: &str,
        name: &str,
        stamp: &TaskStamp,
    ) -> TaskResult<()> {
        let todo = self.task_mut(id, stamp)?;
        let index = step_index(todo, step_id)?;
        let step = &mut todo.steps[index];
        step.title = title(name)?;
        touch_step(step, stamp);
        Ok(())
    }

    pub fn remove_step(&mut self, id: &str, step_id: &str, stamp: &TaskStamp) -> TaskResult<()> {
        let todo = self.task_mut(id, stamp)?;
        let index = step_index(todo, step_id)?;
        let step = &mut todo.steps[index];
        step.deleted = true;
        touch_step(step, stamp);
        Ok(())
    }

    pub fn set_step_done(
        &mut self,
        id: &str,
        step_id: &str,
        done: bool,
        stamp: &TaskStamp,
    ) -> TaskResult<()> {
        let todo = self.task_mut(id, stamp)?;
        let index = step_index(todo, step_id)?;
        let step = &mut todo.steps[index];
        if step.is_done != done {
            step.is_done = done;
            touch_step(step, stamp);
            let entry = JournalEntry::new(
                todo,
                Some(&todo.steps[index]),
                stamp,
                Activity::StepCompleted(done),
            );
            self.log(entry);
        }
        Ok(())
    }

    pub fn record(
        &mut self,
        id: &str,
        step_id: Option<&str>,
        progress: Progress,
        stamp: &TaskStamp,
    ) -> TaskResult<String> {
        stamp.validate()?;
        let todo = self.get(id).ok_or("待办不存在或已删除")?;
        let step = step_id
            .map(|sid| step_index(todo, sid).map(|i| &todo.steps[i]))
            .transpose()?;
        let progress = Progress {
            position: progress.position.trim().to_owned(),
            next_action: progress.next_action.trim().to_owned(),
            question: progress.question.trim().to_owned(),
            note: progress.note.trim().to_owned(),
        };
        if progress == Progress::default() {
            return Err("至少填写一项进展");
        }
        let entry = JournalEntry::new(todo, step, stamp, Activity::Progress(progress));
        let entry_id = entry.id.clone();
        self.log(entry);
        Ok(entry_id)
    }

    /// Most recent nonblank value for each field. A new note alone doesn't
    /// discard the last reading position or the next action.
    pub fn resume(&self, id: &str) -> Resume<'_> {
        let mut result = Resume::default();
        for entry in self.for_task(id) {
            if let Activity::Progress(p) = &entry.kind {
                if !p.position.is_empty() {
                    result.position.get_or_insert(&p.position);
                }
                if !p.next_action.is_empty() {
                    result.next_action.get_or_insert(&p.next_action);
                }
                if !p.note.is_empty() {
                    result.note.get_or_insert(&p.note);
                }
                if result.position.is_some()
                    && result.next_action.is_some()
                    && result.note.is_some()
                {
                    break;
                }
            }
        }
        result
    }

    pub fn open_questions(&self, id: &str) -> Vec<&JournalEntry> {
        let mut answered = HashSet::new();
        let mut questions = Vec::new();
        for entry in self.for_task(id) {
            if let Activity::Answer { question_id, .. } = &entry.kind {
                answered.insert(question_id);
            } else if entry.question().is_some() {
                questions.push(entry);
            }
        }
        questions.retain(|q| !answered.contains(&q.id));
        questions
    }

    pub fn answer(
        &mut self,
        id: &str,
        question_id: &str,
        answer: &str,
        stamp: &TaskStamp,
    ) -> TaskResult<()> {
        stamp.validate()?;
        let todo = self.get(id).ok_or("待办不存在或已删除")?;
        let question = self
            .open_questions(id)
            .into_iter()
            .find(|q| q.id == question_id)
            .ok_or("问题不存在或已解决")?;
        let answer = answer.trim();
        if answer.is_empty() {
            return Err("请填写答案");
        }
        let mut entry = JournalEntry::new(
            todo,
            None,
            stamp,
            Activity::Answer {
                question_id: question.id.clone(),
                answer: answer.to_owned(),
            },
        );
        // An earlier question is still answerable after renaming or removing its step.
        entry.step_id.clone_from(&question.step_id);
        entry.step_title.clone_from(&question.step_title);
        self.log(entry);
        Ok(())
    }
}
