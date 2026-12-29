//! Real CPUI frames with temporary profiles. No system tray or notifications.
use super::*;
use cpui::{Context, Offscreen};

fn demo() -> Chime {
    let profile = Profile::demo().unwrap();
    let desk = profile.open(now_ms()).unwrap();
    Chime::new(desk, profile, None)
}

#[cfg(unix)]
#[test]
fn local_codex_panel_is_opt_in_silent_and_does_not_persist_or_sync_status() {
    use std::os::unix::fs::PermissionsExt;
    let test_dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let dir = test_dir.path().canonicalize().unwrap();
    let profile = Profile::local(dir.clone());
    let desk = profile.open(now_ms()).unwrap();
    let original = std::fs::read(dir.join("workspace.json")).unwrap();
    let mut p = PanelTest::new(Chime::new(desk, profile, None), 540., 2200., ui::light());
    p.app.codex.test_socket = Some(dir.join("test-codex.sock"));
    p.click("设置");
    assert!(p.labels().contains("接收 Codex 状态"));
    assert!(!dir.join(".codex-hook.sock").exists());
    p.click("接收 Codex 状态");
    assert!(dir.join(".codex-hook.sock").exists(), "{}", p.labels());
    p.app.codex.live(
        crate::codex_live::Event::Active {
            id: 5432110,
            approval: true,
            input: false,
        },
        now_ms(),
    );
    p.click("待办");
    assert!(p.labels().contains("待批准 1"), "{}", p.labels());
    p.click("会话详情");
    let text = p.labels();
    assert!(
        text.contains("Codex #1") && !text.contains("5432110"),
        "{text}"
    );
    p.click("设置");
    p.click("停止接收");
    assert!(!dir.join(".codex-hook.sock").exists());
    assert_eq!(std::fs::read(dir.join("workspace.json")).unwrap(), original);
    p.click("待办");
    assert!(!p.labels().contains("待批准"));
}
struct Overlay(Chime);

struct QuickWindow(Chime);

#[test]
fn quick_inbox_can_be_filed_as_an_active_todo_without_retyping() {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().to_owned());
    let mut desk = profile.open(now_ms()).unwrap();
    let id = desk
        .save(now_ms(), |w, at| Ok(w.tasks.capture("以后整理仪器", at)?))
        .unwrap();
    let mut panel = PanelTest::new(Chime::new(desk, profile, None), 470., 530., ui::dark());
    assert!(panel.labels().contains("收件箱  ·  1"));
    panel.click("打开待办");
    panel.click("移到进行中");
    let task = panel.app.desk.data().tasks.get(&id).unwrap();
    assert_eq!(task.source, chime_core::TodoSource::Manual);
    assert_eq!(task.title, "以后整理仪器");
}
impl App for QuickWindow {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.quick_ui(ui);
    }
}

#[test]
fn quick_opens_from_the_header_autofocuses_and_saves_only_on_enter() {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().to_owned());
    let mut panel = PanelTest::new(
        Chime::new(profile.open(now_ms()).unwrap(), profile, None),
        470.,
        530.,
        ui::light(),
    );
    let point = panel.point("一行速记").expect("面板入口");
    panel.ctx.input.pointer = Some(point);
    panel.ctx.input.pressed = true;
    panel.ctx.input.down = true;
    panel.draw();
    panel.ctx.input.down = false;
    panel.ctx.input.released = true;
    let frame = panel.ctx.frame(&mut panel.target, &mut panel.app);
    assert!(frame.open_windows.iter().any(|(w, _)| *w == quick_window()));

    let mut app = QuickWindow(panel.app);
    let mut ctx = Context::new(ui::light());
    let mut target = Offscreen::new(500., 144., 1.).unwrap();
    ctx.frame(&mut target, &mut app);
    ctx.frame(&mut target, &mut app);
    ctx.input.text = "明天14:00 检查实验 #论文".into();
    ctx.frame(&mut target, &mut app);
    ctx.frame(&mut target, &mut app);
    assert!(ctx.accessibility().nodes.iter().any(|(_, n)| n
        .label()
        .or_else(|| n.value())
        .is_some_and(|s| s.contains("定时提醒") && s.contains("14:00"))));
    assert!(app.0.desk.data().reminders.upcoming().is_empty());
    ctx.input.keys.push(cpui::Key::Enter);
    assert!(ctx.frame(&mut target, &mut app).close_window);
    assert_eq!(app.0.desk.data().reminders.upcoming().len(), 1);
    ctx.frame(&mut target, &mut app);
    ctx.input.text = "取消的草稿".into();
    ctx.frame(&mut target, &mut app);
    ctx.input.keys.push(cpui::Key::Escape);
    assert!(ctx.frame(&mut target, &mut app).close_window);
    assert!(app.0.desk.data().tasks.todos.is_empty());
}
impl App for Overlay {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.pet_ui(ui)
    }
}

#[test]
fn clicking_the_pet_opens_the_main_window_without_dragging_it() {
    let mut app = Overlay(demo());
    let mut ctx = Context::new(ui::light());
    let mut target = Offscreen::new_transparent(PET_W, PET_H, 1.).unwrap();
    ctx.frame(&mut target, &mut app);
    ctx.input.pointer = Some((PET_W / 2., PET_H * 0.60));
    ctx.input.pressed = true;
    ctx.input.down = true;
    let frame = ctx.frame(&mut target, &mut app);
    assert!(!frame.drag_window);
    ctx.input.down = false;
    ctx.input.released = true;
    let frame = ctx.frame(&mut target, &mut app);
    assert!(frame.open_windows.iter().any(|(w, _)| *w == Window::MAIN));
}

#[test]
fn a_fresh_panel_has_only_user_content_and_primary_actions_are_reachable() {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().to_owned());
    let desk = profile.open(now_ms()).unwrap();
    let mut app = Chime::new(desk, profile, None);
    let mut ctx = Context::new(ui::light());
    let mut target = Offscreen::new(480., 550., 1.).unwrap();
    ctx.frame(&mut target, &mut app);
    let tree = ctx.accessibility();
    for item in ["待办", "记录", "提醒", "设置", "添加"] {
        assert!(
            tree.nodes.iter().any(|(_, n)| n.label() == Some(item)),
            "缺少控件 {item}"
        );
    }
    assert!(app.desk.data().tasks.todos.is_empty());
}

struct PanelTest {
    app: Chime,
    ctx: Context,
    target: Offscreen,
}

impl PanelTest {
    fn new(app: Chime, width: f32, height: f32, theme: cpui::Theme) -> Self {
        // No animation frame delays between input events in this harness.
        let mut ctx = Context::new(theme.with_motion_effect(cpui::MotionEffect::Feedback, false));
        ctx.set_locale(Locale::zh_cn());
        let mut panel = Self {
            app,
            ctx,
            target: Offscreen::new(width, height, 1.).unwrap(),
        };
        panel.draw();
        panel
    }

    fn draw(&mut self) {
        self.ctx.frame(&mut self.target, &mut self.app);
    }

    fn point(&self, name: &str) -> Option<(f32, f32)> {
        let tree = self.ctx.accessibility();
        let node = &tree.nodes.iter().find(|(_, n)| n.label() == Some(name))?.1;
        let rect = node.bounds()?;
        Some((
            ((rect.x0 + rect.x1) * 0.5) as f32,
            ((rect.y0 + rect.y1) * 0.5) as f32,
        ))
    }

    fn labels(&self) -> String {
        self.ctx
            .accessibility()
            .nodes
            .iter()
            .filter_map(|(_, n)| n.label().or_else(|| n.value()))
            .collect::<Vec<_>>()
            .join(", ")
    }
    fn click(&mut self, name: &str) {
        let (x, y) = self
            .point(name)
            .unwrap_or_else(|| panic!("找不到 {name}。{}", self.labels()));
        assert!((0.0..self.target.snapshot().width as f32).contains(&x));
        assert!(
            (0.0..self.target.snapshot().height as f32).contains(&y),
            "{name} 在屏幕之外 {y}"
        );
        self.ctx.input.pointer = Some((x, y));
        self.ctx.input.pressed = true;
        self.ctx.input.down = true;
        self.draw();
        self.ctx.input.released = true;
        self.ctx.input.down = false;
        self.draw();
        self.draw();
    }
    fn type_in(&mut self, name: &str, text: &str) {
        self.click(name);
        self.ctx.input.text = text.into();
        self.draw();
    }

    /// Optional image export uses CPUI's in-memory test surface, never the user's screen.
    fn snapshot(&self, name: &str) {
        let Some(out) = std::env::var_os("CHIME_TEST_FRAMES") else {
            return;
        };
        let image = self.target.snapshot();
        let mut bytes = format!("P6\n{} {}\n255\n", image.width, image.height).into_bytes();
        for pixel in &image.pixels {
            bytes.extend_from_slice(&pixel.to_be_bytes()[1..]);
        }
        std::fs::write(
            std::path::PathBuf::from(out).join(format!("{name}.ppm")),
            bytes,
        )
        .unwrap();
    }
}

#[test]
fn the_demo_can_resume_answer_log_progress_and_preview_an_allocation_from_the_panel() {
    let mut panel = PanelTest::new(demo(), 540., 690., ui::light());
    panel.snapshot("home");
    panel.click("继续");
    panel.snapshot("task");
    panel.type_in("问题答案", "见引理 2");
    panel.click("已解决");
    let id = panel.app.desk.data().continue_task().unwrap().id.clone();
    assert!(panel.app.desk.data().tasks.open_questions(&id).is_empty());
    panel.click("记进度");
    panel.snapshot("progress");
    panel.type_in("停在哪里", "第 15 页");
    panel.click("保存进度");
    assert_eq!(
        panel.app.desk.data().tasks.resume(&id).position,
        Some("第 15 页")
    );
    panel.click("记录");
    panel.snapshot("journal");
    assert!(panel.labels().contains("见引理 2"));
    panel.click("提醒");
    panel.snapshot("alarms");
    panel.click("已获批");
    panel.snapshot("allocation");
    panel.click("保存提醒");
    panel.snapshot("renew");
    let alarms = &panel.app.desk.data().reminders;
    assert_eq!(alarms.reminders.len(), 1);
    assert_eq!(alarms.upcoming().len(), 2);
    panel.click("设置");
    panel.snapshot("settings");
}

#[test]
fn a_new_task_can_be_created_and_broken_into_steps_on_a_compact_panel() {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().into());
    let desk = profile.open(now_ms()).unwrap();
    let mut panel = PanelTest::new(Chime::new(desk, profile, None), 470., 540., ui::dark());
    panel.snapshot("empty");
    panel.type_in("新待办", "写一篇笔记");
    panel.click("添加");
    panel.snapshot("new");
    panel.type_in("新步骤", "整理资料");
    panel.click("加步骤");
    panel.click("勾选 整理资料");
    assert_eq!(panel.app.desk.data().tasks.entries.len(), 1);
    panel.click("编辑");
    panel.snapshot("edit");
    panel.click("设置截止时间");
    panel.snapshot("deadline");
}

#[test]
fn primary_save_actions_are_visible_even_at_the_minimum_panel_height() {
    let mut panel = PanelTest::new(demo(), 470., 460., ui::dark());
    panel.click("继续");
    panel.click("记进度");
    panel.snapshot("compact-progress");
    for (tab, action) in [("待办", "保存进度"), ("提醒", "保存提醒")] {
        if tab == "提醒" {
            panel.click("提醒");
            panel.click("已获批");
            panel.snapshot("compact-allocation");
        }
        let (x, y) = panel
            .point(action)
            .unwrap_or_else(|| panic!("缺少 {action}。{}", panel.labels()));
        assert!(x > 0. && x < 470. && y < 445., "{action} 被挡住");
    }
}

#[test]
fn opening_a_due_notice_preserves_the_other_alarm_being_edited() {
    let mut panel = PanelTest::new(demo(), 540., 690., ui::light());
    panel.click("提醒");
    panel.click("定时提醒");
    panel.type_in("提醒名称", "晚些核对推导");
    let now = now_ms();
    let desk = &mut panel.app.desk;
    desk.add_once("临时插入的提醒", None, now - 50, now - 100)
        .unwrap();
    assert_eq!(desk.poll(now).unwrap().len(), 1);
    panel.draw();
    panel.click("查看提醒");
    panel.click("知道了");
    panel.click("继续编辑");
    panel.click("保存提醒");
    let reminders = &panel.app.desk.data().reminders;
    assert!(reminders
        .upcoming()
        .iter()
        .any(|o| o.title == "晚些核对推导"));
    assert!(reminders.unacknowledged().is_empty());
}

#[test]
fn a_form_validation_error_keeps_the_edited_fields_and_can_be_corrected() {
    let mut panel = PanelTest::new(demo(), 540., 690., ui::light());
    panel.click("提醒");
    panel.click("定时提醒");
    panel.click("保存提醒");
    assert!(
        panel.labels().contains("未来的提醒时间"),
        "{}",
        panel.labels()
    );
    panel.type_in("提醒名称", "查看队列");
    panel.click("保存提醒");
    assert_eq!(panel.app.desk.data().reminders.reminders.len(), 2);
}

#[test]
fn renewal_and_release_keep_one_plan_and_an_explicit_end_in_history() {
    let mut panel = PanelTest::new(demo(), 540., 690., ui::light());
    panel.click("提醒");
    panel.click("已获批");
    panel.click("保存提醒");
    let old = panel.app.desk.data().reminders.upcoming()[0].due_ms;
    panel.click("修改或续期");
    panel.click("续 7 天");
    panel.click("保存提醒");
    assert_eq!(
        panel.app.desk.data().reminders.upcoming()[0].due_ms,
        old + 7 * calendar::DAY
    );
    panel.click("提前释放");
    panel.click("确认");
    assert!(panel.app.desk.data().reminders.upcoming().is_empty());
    panel.click("查看历史");
    assert!(panel.labels().contains("已提前释放"), "{}", panel.labels());
}

struct Notice(Chime);
impl App for Notice {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.notice_ui(ui);
    }
}

#[test]
fn a_new_local_notice_mentions_the_new_alarm_even_if_older_ones_are_pending() {
    let mut app = Notice(demo());
    let now = now_ms();
    let desk = &mut app.0.desk;
    desk.add_once("旧提醒", None, now - 50, now - 100).unwrap();
    desk.poll(now - 45).unwrap();
    desk.add_once("新提醒", None, now - 5, now - 40).unwrap();
    desk.poll(now).unwrap();
    app.0.notice_until = Some(now + 15_000);
    let mut ctx = Context::new(ui::light());
    let mut target = Offscreen::new_transparent(314., 112., 1.).unwrap();
    ctx.frame(&mut target, &mut app);
    let tree = ctx.accessibility();
    assert!(tree
        .nodes
        .iter()
        .any(|(_, n)| n.label() == Some("新提醒") || n.value() == Some("新提醒")));
}

#[test]
fn a_deadline_can_drive_a_linked_alarm_that_stops_on_completion() {
    let mut panel = PanelTest::new(demo(), 470., 690., ui::light());
    panel.click("继续");
    let t = panel.app.desk.data().continue_task().unwrap();
    let id = t.id.clone();
    let due = t.deadline_ms.unwrap().div_euclid(calendar::MINUTE) * calendar::MINUTE;
    panel.click("加提醒");
    panel.click("用截止时间");
    panel.snapshot("linked");
    panel.click("保存提醒");
    let book = &panel.app.desk.data().reminders;
    let linked = book
        .reminders
        .iter()
        .find(|r| r.todo_id.as_ref() == Some(&id))
        .unwrap();
    assert!(book
        .upcoming()
        .iter()
        .any(|o| o.reminder_id == linked.id && o.due_ms == due));
    panel.click("待办");
    panel.click("完成待办");
    let w = panel.app.desk.data();
    assert!(w.tasks.get(&id).unwrap().is_completed);
    assert_eq!(w.reminders.upcoming().len(), 1);
    assert!(w.reminders.upcoming()[0].title.contains("HPC"));
}

#[test]
fn notification_click_prioritizes_its_occurrence_and_snooze_keeps_original_time() {
    let mut panel = PanelTest::new(demo(), 540., 690., ui::light());
    let now = now_ms();
    let desk = &mut panel.app.desk;
    let older = desk
        .add_once("先到的提醒", None, now - 80, now - 100)
        .unwrap();
    let newer = desk
        .add_once("后到的提醒", None, now - 20, now - 90)
        .unwrap();
    let due = desk.poll(now).unwrap();
    assert_eq!(older, due[0].reminder_id);
    panel.app.panel.show_occurrence(due[0].id.clone());
    panel.draw();
    panel.click("知道了");
    let pending = panel.app.desk.data().reminders.unacknowledged();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].reminder_id, newer);
    panel.click("10 分钟后");
    let book = &panel.app.desk.data().reminders;
    assert!(book.unacknowledged().is_empty());
    let next = book.upcoming()[0];
    assert_eq!(next.scheduled_ms, now - 20);
    assert!(next.due_ms >= now + 10 * calendar::MINUTE);
}

#[test]
fn pairing_is_explicit_validates_the_alias_and_can_be_paused_with_data_intact() {
    let tmp = tempfile::tempdir().unwrap();
    let p = Profile::local(tmp.path().into());
    let desk = p.open(now_ms()).unwrap();
    let mut panel = PanelTest::new(Chime::new(desk, p, None), 470., 690., ui::light());
    panel.click("设置");
    panel.click("设置同步");
    panel.click("连接 Ubuntu");
    panel.type_in("SSH 主机别名", "-oBad");
    panel.click("启用同步");
    assert_eq!(panel.app.desk.data().sync, crate::replica::SyncConfig::Off);
    assert!(panel.labels().contains("请填写已有的 SSH"));
    panel.click("取消设置");
    panel.click("设置同步");
    panel.click("连接 Ubuntu");
    panel.type_in("SSH 主机别名", "my-ubuntu");
    panel.snapshot("pair");
    panel.click("启用同步");
    assert_eq!(
        panel.app.desk.data().sync,
        crate::replica::SyncConfig::ssh("my-ubuntu", "main")
    );
    panel.snapshot("sync");
    panel.click("暂停同步");
    assert_eq!(panel.app.desk.data().sync, crate::replica::SyncConfig::Off);
    panel
        .app
        .desk
        .save(now_ms(), |w, s| Ok(w.tasks.create("暂停时添加", s)?))
        .unwrap();
    panel.click("继续同步");
    assert_eq!(
        panel.app.desk.data().sync,
        crate::replica::SyncConfig::ssh("my-ubuntu", "main")
    );
    assert_eq!(panel.app.desk.data().journal.len(), 1);
}

#[test]
fn saved_hpc_template_can_be_used_on_another_desktop_without_copying_a_resource_name() {
    use crate::replica::SyncConfig;
    let tmp = tempfile::tempdir().unwrap();
    let p = Profile::local(tmp.path().join("one"));
    let mut desk = p.open(now_ms()).unwrap();
    desk.configure(SyncConfig::host("hpc")).unwrap();
    let mut panel = PanelTest::new(Chime::new(desk, p, None), 540., 690., ui::light());
    panel.click("提醒");
    panel.click("HPC 已获批");
    panel.click("15 分钟");
    panel.click("保存为默认 HPC 模板");
    panel.snapshot("defaults");
    panel.click("保存提醒");
    let delta = panel
        .app
        .desk
        .data()
        .journal
        .since(&Default::default())
        .unwrap();
    assert_eq!(delta.len(), 1);
    let q = Profile::local(tmp.path().join("two"));
    let mut remote = q.open(now_ms()).unwrap();
    remote
        .configure(SyncConfig::ssh("my-ubuntu", "hpc"))
        .unwrap();
    remote.receive(&delta).unwrap();
    let mut other = PanelTest::new(Chime::new(remote, q, None), 540., 690., ui::light());
    other.click("提醒");
    other.click("HPC 已获批");
    other.click("保存提醒");
    assert_eq!(other.app.desk.data().reminders.upcoming().len(), 6);
}

#[test]
fn an_open_task_editor_does_not_revert_an_incoming_deadline_when_saving_its_note() {
    let mut panel = PanelTest::new(demo(), 540., 690., ui::light());
    panel.click("继续");
    panel.click("编辑");
    panel.type_in("目标与说明", "已核对");
    let t = panel.app.desk.data().continue_task().unwrap().clone();
    let next = now_ms() + 8 * calendar::DAY;
    panel
        .app
        .desk
        .save(now_ms(), |w, at| {
            Ok(w.tasks.edit(&t.id, "新的标题", &t.notes, Some(next), at)?)
        })
        .unwrap();
    panel.draw();
    panel.click("保存修改");
    let current = panel.app.desk.data().tasks.get(&t.id).unwrap();
    assert_eq!(current.title, "新的标题");
    assert_eq!(current.deadline_ms, Some(next));
    assert!(current.notes.contains("已核对"));
}

#[test]
fn a_title_conflict_in_an_open_editor_is_reviewed_before_overwriting_either_version() {
    let mut panel = PanelTest::new(demo(), 540., 690., ui::light());
    panel.click("继续");
    panel.click("编辑");
    panel.type_in("待办标题", "甲");
    panel.type_in("目标与说明", "这条别丢");
    let t = panel.app.desk.data().continue_task().unwrap().clone();
    panel
        .app
        .desk
        .save(now_ms(), |w, at| {
            Ok(w.tasks.edit(&t.id, "乙", &t.notes, None, at)?)
        })
        .unwrap();
    panel.draw();
    panel.click("保存修改");
    assert!(panel.labels().contains("采用对端修改"));
    assert_eq!(panel.app.desk.data().tasks.get(&t.id).unwrap().title, "乙");
    panel.click("采用对端修改");
    panel.click("保存修改");
    let task = panel.app.desk.data().tasks.get(&t.id).unwrap();
    assert_eq!(task.title, "乙");
    assert!(task.notes.contains("这条别丢"));
}

#[test]
fn optional_standalone_relay_is_selected_explicitly_and_has_a_local_alias() {
    let tmp = tempfile::tempdir().unwrap();
    let profile = Profile::local(tmp.path().into());
    let desk = profile.open(now_ms()).unwrap();
    let mut panel = PanelTest::new(Chime::new(desk, profile, None), 470., 690., ui::light());
    panel.click("设置");
    panel.click("设置同步");
    panel.click("独立中转");
    assert!(panel.labels().contains("明文"));
    panel.type_in("SSH 主机别名", "my-relay");
    panel.snapshot("relay");
    panel.click("启用同步");
    let local = panel.app.desk.data();
    assert!(matches!(
        local.sync,
        crate::replica::SyncConfig::Relay { .. }
    ));
    assert!(!serde_json::to_string(&local.journal)
        .unwrap()
        .contains("my-relay"));
    panel.click("更改连接");
    panel.click("连接 Ubuntu");
    assert!(!panel.labels().contains("my-relay"));
}

#[test]
fn a_person_can_review_cli_edits_and_deletions_inside_the_journal() {
    let root = tempfile::tempdir().unwrap();
    let p = Profile::local(root.path().into());
    let mut desk = p.open(0).unwrap();
    let mut write = |action: &str, params: serde_json::Value| {
        crate::agent::execute(
            &mut desk,
            crate::agent::Request {
                actor: Some("reading-assistant".into()),
                action: action.into(),
                params,
                ..Default::default()
            },
            now_ms(),
        )
        .unwrap()
    };
    let task = write(
        "todo.add",
        serde_json::json!({"title":"读论文 · 注意力机制","notes":"第 8 页"}),
    );
    let id = &task["result"]["id"];
    write(
        "todo.update",
        serde_json::json!({"id":id,"notes":"第 12 页"}),
    );
    let mut panel = PanelTest::new(Chime::new(desk, p, None), 540., 690., ui::light());
    panel.click("记录");
    panel.click("修改记录");
    assert!(panel.labels().contains("reading-assistant"));
    panel.click("查看改动");
    let labels = panel.labels();
    assert!(
        labels.contains("第 8 页") && labels.contains("第 12 页"),
        "{labels}"
    );
    panel.snapshot("audit");
    panel.click("收起改动");
    panel
        .app
        .desk
        .delete(id.as_str().unwrap(), now_ms())
        .unwrap();
    panel.draw();
    assert!(panel.labels().contains("删除待办"));
    panel.click("仅看 CLI");
    assert!(!panel.labels().contains("删除待办"));
    assert!(panel.labels().contains("reading-assistant"));
    panel.click("仅看 CLI");
    assert!(panel.labels().contains("删除待办"));
    panel.click("查看改动");
    assert!(panel.labels().contains("第 12 页"));
    panel.click("每日进度");
    assert!(panel.labels().contains("这天还没有记录"));
}

#[test]
fn watch_panel_pins_an_auto_target_and_keeps_only_pending_drops_in_view() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().to_owned());
    let mut desk = profile.open(now_ms()).unwrap();
    let rows = (1..=3)
        .map(|i| {
            json!({
                "id":format!("auto-aa036003-3c87-48dd-b865-73bcf718383{i}"),
                "code":format!("60000{i}"),"market_symbol":format!("sh60000{i}"),
                "name":format!("示例主档{i}"),
                "analysis_source":"research:172f9cc6-7770-465a-bff2-4337793b51d1",
                "direction":"buy_below","target_price":8.0,"buffer_percent":0,"expires_at_ms":null
            })
        })
        .collect::<Vec<_>>();
    let reconcile = |desk: &mut workspace::Desk, rules: serde_json::Value| {
        desk.save(now_ms(), |w, at| {
            agent::prices::write("price.reconcile", json!({"rules":rules}), w, at)
        })
        .unwrap();
    };
    reconcile(&mut desk, json!(rows));
    let mut p = PanelTest::new(Chime::new(desk, profile, None), 540., 960., ui::light());
    p.click("盯盘");
    assert!(
        p.labels().contains("自动前十") && !p.labels().contains("编辑价位"),
        "{}",
        p.labels()
    );
    p.click("固定为手动");
    p.click("确认固定");
    let manual = p
        .app
        .desk
        .data()
        .alerts
        .iter()
        .find(|r| r.auto_selected.is_none())
        .unwrap();
    assert_eq!(manual.code, "600001");
    assert_eq!(
        manual.analysis_source,
        rows[0]["analysis_source"].as_str().unwrap()
    );
    let now = now_ms();
    p.app
        .desk
        .update_at("market", now, |w| {
            let r = w.alerts.iter_mut().find(|r| r.code == "600002").unwrap();
            let signal = r.next_signal(7.98, now - 2000, "sina", now).unwrap();
            r.trigger(signal, now);
            Ok(())
        })
        .unwrap();
    reconcile(&mut p.app.desk, json!([]));
    p.draw();
    let labels = p.labels();
    assert!(
        labels.contains("编辑价位")
            && labels.contains("已离榜")
            && labels.contains("示例主档2")
            && !labels.contains("示例主档3"),
        "{labels}"
    );
    p.click("知道了");
    assert!(!p.labels().contains("示例主档2") && p.labels().contains("示例主档1"));
    assert_eq!(
        p.app
            .desk
            .data()
            .alerts
            .iter()
            .filter(|r| r.active_at(now))
            .count(),
        1
    );
}

#[test]
fn watch_panel_adds_a_rule_pauses_locally_and_preserves_event_price_on_ack() {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().to_owned());
    let mut p = PanelTest::new(
        Chime::new(profile.open(now_ms()).unwrap(), profile, None),
        540.,
        690.,
        ui::light(),
    );
    p.click("盯盘");
    p.snapshot("watch-empty");
    p.click("添加价位");
    p.type_in("证券代码", "510300");
    p.type_in("名称（可选）", "示例 ETF");
    p.type_in("目标价", "3.950");
    p.snapshot("watch-edit");
    p.click("保存价位");
    assert_eq!(p.app.desk.data().alerts.len(), 1, "{}", p.labels());
    assert_eq!(p.app.desk.data().alerts[0].target_price, 3.95);
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-25T10:27:00+08:00")
        .unwrap()
        .timestamp_millis();
    p.app
        .desk
        .update_at("market", now - 5000, |w| {
            let r = &mut w.alerts[0];
            let signal = r.next_signal(3.98, now - 6000, "sina", now - 5000).unwrap();
            r.trigger(signal, now - 5000);
            Ok(())
        })
        .unwrap();
    p.app.desk.quotes.insert(
        "sh510300".to_owned(),
        quotes::Quote {
            symbol: "sh510300".into(),
            name: "示例 ETF".into(),
            price: 4.02,
            open: 4.01,
            previous_close: Some(3.99),
            at_ms: now - 3000,
            source: "sina".into(),
        },
    );
    p.draw();
    p.snapshot("watch");
    assert!(
        p.labels().contains("4.020") && p.labels().contains("3.980"),
        "{}",
        p.labels()
    );
    p.click("知道了");
    assert!(p.app.desk.data().alerts[0].acknowledged_at_ms.is_some());
    let version = p.app.desk.data().journal.version();
    p.click("暂停盯盘");
    assert!(p.app.desk.data().preferences.market_paused);
    assert_eq!(version, p.app.desk.data().journal.version());
    p.click("恢复盯盘");
    assert!(!p.app.desk.data().preferences.market_paused);
    p.click("编辑价位");
    p.click("向上接近");
    p.click("保存价位");
    let rule = &p.app.desk.data().alerts[0];
    assert_eq!(rule.direction, chime_core::AlertDirection::SellAbove);
    assert!(rule.signal.is_none());
    assert!(rule.acknowledged_at_ms.is_none());
    p.click("删除价位");
    p.click("确认删除");
    assert!(p.app.desk.data().alerts[0].deleted);
}

#[test]
fn watch_draft_survives_an_alert_and_its_save_is_reachable_on_small_screens() {
    let mut p = PanelTest::new(demo(), 470., 460., ui::dark());
    p.click("盯盘");
    p.click("添加价位");
    p.type_in("证券代码", "159915");
    p.type_in("目标价", "2.05");
    p.snapshot("watch-small");
    p.app.panel.show_market();
    p.draw();
    p.click("继续编辑");
    p.click("保存价位");
    assert_eq!(p.app.desk.data().alerts.len(), 2, "{}", p.labels());
    assert_eq!(p.app.desk.data().alerts[1].target_price, 2.05);
}

#[path = "ui/tools_tests.rs"]
mod tools_tests;

#[test]
fn bookmark_clicks_from_task_and_home_use_the_local_link_without_automatic_launch() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    let mut app = demo();
    let before = serde_json::to_vec(app.desk.data()).unwrap();
    app.bookmarks.launch = |request| {
        assert_eq!(
            request.args.last().unwrap(),
            "https://arxiv.org/abs/2401.12345v2"
        );
        OPENED.fetch_add(1, Ordering::Relaxed);
        Ok(())
    };
    let mut p = PanelTest::new(app, 470., 690., ui::light());
    assert!(p.point("接着干").is_none());
    p.click("继续");
    p.click("添加书签");
    p.type_in("书签地址", "arXiv:2401.12345v2");
    p.snapshot("bookmark-edit");
    p.click("保存书签");
    assert_eq!(OPENED.load(Ordering::Relaxed), 0);
    p.click("接着干");
    assert_eq!(OPENED.load(Ordering::Relaxed), 1);
    p.click("全部待办");
    p.snapshot("bookmark-home");
    p.click("接着干");
    assert_eq!(OPENED.load(Ordering::Relaxed), 2);
    p.click("看待办");
    p.click("修改书签");
    p.click("移除书签");
    assert!(p.point("接着干").is_none());
    p.click("全部待办");
    assert!(p.point("接着干").is_none());
    assert_eq!(serde_json::to_vec(p.app.desk.data()).unwrap(), before);
}

#[test]
fn briefings_can_be_read_and_scheduled_without_interrupting_a_price_draft() {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::local(dir.path().to_owned());
    let mut desk = profile.open(now_ms()).unwrap();
    desk.save(now_ms(), |w, at| {
        let id = w.tasks.capture("读论文", at)?;
        w.tasks.set_completed(&id, true, at)?;
        Ok(())
    })
    .unwrap();
    let app = Chime::new(desk, profile, None);
    let mut p = PanelTest::new(app, 470., 560., ui::light());
    p.click("盯盘");
    p.click("微简报");
    p.click("14:55");
    p.click("收盘");
    assert!(p.labels().contains("读论文"), "{}", p.labels());
    p.snapshot("recap");
    let reloaded = Profile::local(dir.path().to_owned())
        .open(now_ms())
        .unwrap();
    assert_eq!(
        reloaded.data().preferences.brief.focus,
        briefing::Focus::At1455
    );
    p.click("返回盯盘");
    p.click("添加价位");
    p.type_in("证券代码", "510300");
    p.app.panel.show_brief(briefing::Slot::Morning);
    p.draw();
    p.click("返回盯盘");
    p.click("继续编辑");
    p.type_in("目标价", "3.920");
    p.click("保存价位");
    assert_eq!(p.app.desk.data().alerts[0].code, "510300", "{}", p.labels());
}

#[test]
fn tray_start_is_explicit_and_a_quick_capture_wins_over_a_hidden_panel() {
    use commands::Start;
    let mode = |s: &str| Start::parse(s.split_whitespace().map(std::ffi::OsString::from));
    assert_eq!(mode(""), Start::Panel);
    assert_eq!(mode("--data-dir --tray"), Start::Panel);
    assert_eq!(mode("--data-dir abc --tray"), Start::Tray);
    assert_eq!(mode("--tray --quick"), Start::Quick);
    assert_eq!(mode("--quick --tray"), Start::Quick);
}
