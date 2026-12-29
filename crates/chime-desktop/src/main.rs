mod agent;
mod background;
mod bookmarks;
mod bridge;
mod briefing;
mod calendar;
#[cfg(unix)]
mod codex_hook;
#[cfg(unix)]
mod codex_live;
#[cfg(unix)]
mod codex_status;
mod commands;
mod exchange;
#[cfg(test)]
mod interaction;
mod market;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod monitor;
#[cfg(unix)]
mod phone;
mod platform;
#[cfg(unix)]
mod push;
mod quotes;
mod replica;
mod sprites;
mod ssh_link;
mod timer;
mod tools;
mod ui;
mod verre;
mod workspace;

use calendar::{now_ms, short};
use chime_core::reminders::ReminderKind;
use cpui::{App, AppControl, Bitmap, CursorIcon, IconName, Locale, Options, Ui, Window};
use cpui_desktop::SingleInstance;
use platform::{Platform, PlatformEvent};
use std::{collections::HashSet, time::Duration};
use timer::Timer;
use ui::quick::{quick_options, quick_window, Quick};
use ui::Panel;
use workspace::{Desk, Profile};

const PET_W: f32 = 156.;
const PET_H: f32 = 168.;
fn pet() -> Window {
    Window::named("companion")
}
fn notice() -> Window {
    Window::named("alarm")
}
fn price_notice() -> Window {
    Window::named("price")
}

fn default_pet() -> Bitmap {
    Bitmap::from_png(include_bytes!("../assets/pet.png")).expect("bundled Chime artwork")
}

fn options(title: &str) -> Options {
    Options::new(title)
        .app_id("io.github.liyian2.chime")
        .locale(Locale::zh_cn())
        .themes(ui::light(), ui::dark())
}
fn panel_options() -> Options {
    options("Chime")
        .size(540, 690)
        .min_size(470, 460)
        .centered()
}
fn floating(title: &str, width: f32, height: f32) -> Options {
    options(title)
        .size(width, height)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .focused(false)
        .skip_taskbar(true)
}

struct Chime {
    desk: Desk,
    profile: Profile,
    panel: Panel,
    quick: Quick,
    tray_start: bool,
    tools: tools::Tools,
    bookmarks: ui::bookmarks::View,
    bitmap: Bitmap,
    sprites: sprites::Companion,
    pet_position: Option<(f32, f32)>,
    through: bool,
    instance: Option<SingleInstance>,
    platform: Option<Platform>,
    timer: Option<Timer>,
    pending: HashSet<String>,
    notice_until: Option<i64>,
    price_until: Option<i64>,
    retry_after: i64,
    background: background::Background,
    market: market::Market,
    briefs: ui::brief::Briefs,
    verre: verre::Monitor,
    #[cfg(unix)]
    codex: codex_status::Monitor,
    #[cfg(unix)]
    push: push::Push,
    #[cfg(unix)]
    phone: Option<phone::Phone>,
    #[cfg(unix)]
    cli: Option<agent::ipc::Server>,
    owner: Option<agent::ipc::Foreground>,
}
impl Chime {
    fn new(desk: Desk, profile: Profile, instance: Option<SingleInstance>) -> Self {
        let bitmap = workspace::env_path("CHIME_PET_PNG")
            .into_iter()
            .chain([std::path::PathBuf::from("assets/pet_idle.png")])
            .find_map(|path| Bitmap::from_png(&std::fs::read(path).ok()?).ok())
            .unwrap_or_else(default_pet);
        let pending = desk
            .data()
            .reminders
            .unacknowledged()
            .iter()
            .map(|o| o.id.clone())
            .collect();
        Self {
            bookmarks: ui::bookmarks::View::new(&profile.dir),
            market: market::Market::new(&profile.dir),
            briefs: Default::default(),
            verre: verre::Monitor::default(),
            #[cfg(unix)]
            codex: Default::default(),
            #[cfg(unix)]
            push: push::Push::load(&profile),
            #[cfg(unix)]
            phone: None,
            desk,
            profile,
            instance,
            bitmap,
            sprites: sprites::Companion::new(workspace::home()),
            pending,
            pet_position: None,
            through: false,
            platform: None,
            timer: None,
            notice_until: None,
            price_until: None,
            retry_after: 0,
            background: background::Background::default(),
            #[cfg(unix)]
            cli: None,
            owner: None,
            panel: Panel::default(),
            quick: Quick::default(),
            tray_start: false,
            tools: tools::Tools::default(),
        }
    }

    fn set_pet(&mut self, visible: bool) -> Result<(), String> {
        self.desk.save(now_ms(), |w, _| {
            w.preferences.show_pet = visible;
            Ok(())
        })?;
        self.through = false;
        Ok(())
    }

    fn open_alerts(&mut self, ui: &mut Ui<'_>) {
        self.panel.show_alarms();
        ui.open_window(Window::MAIN, panel_options());
    }

    fn pet_ui(&mut self, ui: &mut Ui<'_>) {
        use chime_core::{tasks::Activity, PetAction};
        let before = self.pet_position;
        ui.set_click_through(self.through);
        if self.pet_position.is_none() {
            if let Some(screen) = ui.window_monitor() {
                let area = screen.work_area;
                let position = (area.x + area.w - PET_W - 22., area.y + area.h - PET_H - 14.);
                ui.set_window_position(position.0, position.1);
                self.pet_position = Some(position);
            }
        } else if let Some(pos) = ui.window_position() {
            self.pet_position = Some(pos);
        }
        let w = self.desk.data();
        let count = w
            .tasks
            .todos
            .iter()
            .filter(|t| !t.deleted && !t.is_completed)
            .count();
        let due = w.reminders.unacknowledged().len();
        let now = now_ms();
        let price = w.alerts.iter().filter(|a| a.outstanding(now)).count();
        let dx = before.zip(self.pet_position).map_or(0., |(a, b)| b.0 - a.0);
        let paused = w.preferences.pet_paused;
        let recent = w
            .tasks
            .entries
            .last()
            .filter(|e| (0..3000).contains(&now.saturating_sub(e.stamp.at_ms)))
            .map(|e| &e.kind);
        let agent_label = self.agent_label();
        let action = match recent {
            _ if dx > 0.5 => PetAction::RunRight,
            _ if dx < -0.5 => PetAction::RunLeft,
            _ if due > 0 => PetAction::AlertTodo,
            _ if price > 0 => PetAction::AlertStock,
            _ if self.verre.summary().is_some_and(|s| s.failed_count > 0) => PetAction::AlertTodo,
            #[cfg(unix)]
            _ if self.codex.pending().is_some() => PetAction::Waiting,
            _ if self
                .verre
                .summary()
                .is_some_and(|s| s.question_count + s.pending_count > 0) =>
            {
                PetAction::Waiting
            }
            Some(Activity::TodoCompleted(true) | Activity::StepCompleted(true)) => PetAction::Happy,
            Some(Activity::Progress(p)) if !p.question.is_empty() => PetAction::Waiting,
            Some(_) => PetAction::Review,
            None => PetAction::Idle,
        };
        let title = if ui.files_hovering() {
            "松手暂存".into()
        } else if due > 0 {
            format!("{due} 条提醒")
        } else if price > 0 {
            format!("{price} 条价位")
        } else if let Some(label) = agent_label {
            label
        } else if count > 0 {
            format!("待办 {count}")
        } else {
            "Chime".into()
        };
        let theme = ui.theme();
        ui.column()
            .fill()
            .items_center()
            .justify_end()
            .gap(2)
            .p(3)
            .children(|ui| {
                ui.row()
                    .drag_window()
                    .items_center()
                    .gap(5)
                    .bg(theme.surface)
                    .rounded_full()
                    .px(9)
                    .py(4)
                    .border(1, theme.border)
                    .children(|ui| {
                        ui.icon(IconName::GripVertical)
                            .size(13)
                            .text_color(theme.muted_foreground);
                        ui.text(&title)
                            .text_sm()
                            .font_semibold()
                            .text_color(if due > 0 { theme.danger } else { theme.accent });
                    });
                let (_, hit) = ui
                    .column()
                    .items_center()
                    .w_fill()
                    .children_with_response(|ui| {
                        if let Some((image, next)) =
                            self.sprites.frame(ui.elapsed(), action, paused)
                        {
                            if let Some(delay) = next {
                                ui.request_repaint_after(delay);
                            }
                            ui.image(image)
                                .size(128. * 192. / 208., 128)
                                .alt("打开 Chime");
                        } else {
                            ui.image(&self.bitmap).size(128, 128).alt("打开 Chime");
                        }
                    });
                if !paused && self.sprites.hover(hit.hovered()) {
                    ui.request_repaint();
                }
                if hit.hovered() {
                    ui.set_cursor(CursorIcon::Pointer);
                }
                if !self.through {
                    ui.tooltip(&hit, "点击打开面板，拖动上方标签移动");
                    if hit.clicked() {
                        if due > 0 {
                            self.open_alerts(ui)
                        } else {
                            if price > 0 {
                                self.panel.show_market();
                            } else if self.agent_label().is_some() {
                                self.show_agent_activity();
                            }
                            ui.open_window(Window::MAIN, panel_options())
                        }
                    }
                }
            });
    }

    /// When system notifications are off or unavailable, show one small,
    /// non-focusing notice. Outstanding occurrences remain in the panel.
    fn notice_ui(&mut self, ui: &mut Ui<'_>) {
        let now = now_ms();
        let Some(end) = self.notice_until.filter(|&end| end > now) else {
            ui.close_window();
            return;
        };
        let due = self.desk.data().reminders.unacknowledged();
        let Some(first) = due.iter().max_by_key(|o| (o.fired_at_ms, o.due_ms)) else {
            ui.close_window();
            return;
        };
        if let Some(screen) = ui.window_monitor() {
            let area = screen.work_area;
            ui.set_window_position(area.x + area.w - 338., area.y + 24.);
        }
        ui.request_repaint_after(Duration::from_millis((end - now) as u64));
        let (_, hit) = ui.card().fill().gap(6).p(14).children_with_response(|ui| {
            ui.row().items_center().gap(8).w_fill().children(|ui| {
                ui.icon(IconName::Bell);
                ui.text(format!("Chime  ·  {} 条提醒", due.len()))
                    .font_semibold();
                ui.spacer();
                if ui
                    .button("收起")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .icon_only()
                    .tooltip("收起")
                    .clicked()
                {
                    ui.close_window();
                }
            });
            ui.text(&first.title).font_semibold().truncate().w_fill();
            ui.text("点此查看或稍后提醒").muted().text_sm();
        });
        if hit.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if hit.clicked() {
            self.open_alerts(ui);
            ui.close_window();
        }
    }

    fn check_alarms(&mut self, app: &mut AppControl<'_>, now: i64) -> Option<i64> {
        if self.retry_after > now {
            return Some(self.retry_after);
        }
        let platform = self.platform.as_ref()?;
        let due = self
            .background
            .deadline(&self.desk, now)
            .is_some_and(|at| at <= now);
        let newly = match if due {
            self.desk.poll(now)
        } else {
            Ok(Vec::new())
        } {
            Ok(newly) => newly,
            Err(e) => {
                self.panel.error(e);
                self.retry_after = now + 15_000;
                return Some(self.retry_after);
            }
        };
        self.retry_after = 0;
        #[cfg(unix)]
        self.push.reminders(&newly, now);
        let w = self.desk.data();
        let outstanding: HashSet<_> = w
            .reminders
            .unacknowledged()
            .into_iter()
            .map(|o| o.id.clone())
            .collect();
        for id in self.pending.difference(&outstanding) {
            platform.clear(id);
        }
        self.pending = outstanding;
        if self.pending.is_empty() && app.windows().contains(&notice()) {
            app.close_window(notice());
        }
        let mut local_notice = false;
        for o in newly {
            if w.preferences.notifications && !self.profile.is_demo() {
                let body = match w.reminders.get(&o.reminder_id).map(|r| &r.kind) {
                    Some(ReminderKind::HpcAllocation { expires_at_ms, .. }) => {
                        format!("资源将在 {} 回收", short(*expires_at_ms))
                    }
                    Some(ReminderKind::HpcQueue) => "查看资源是否已获批".into(),
                    _ => format!("计划于 {} 提醒", short(o.scheduled_ms)),
                };
                match platform.notify(&o.id, &o.title, &body) {
                    Ok(()) => continue,
                    Err(e) => self.panel.error(format!("{e}。已切换到桌面提示。")),
                }
            }
            local_notice = true;
        }
        if local_notice {
            self.notice_until = Some(now + 15_000);
            // Opening an existing CPUI window focuses it. A second alarm only
            // changes the existing notice's text and extends its timeout.
            if !app.windows().contains(&notice()) {
                app.open_window(notice(), floating("Chime 提醒", 314., 112.));
            }
        }
        self.background.deadline(&self.desk, now)
    }
}

impl App for Chime {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.platform.is_none() {
            self.platform = Some(Platform::new(app.waker(), self.instance.take()));
            if !self.profile.is_demo() {
                self.verre.restore(&self.profile.dir, app.waker());
                #[cfg(unix)]
                self.codex.restore(&self.profile.dir, app.waker());
            }
            #[cfg(unix)]
            if let Some(owner) = self.owner.as_ref().filter(|_| !self.profile.is_demo()) {
                match agent::ipc::Server::start(&owner.writer, app.waker()) {
                    Ok(server) => self.cli = Some(server),
                    Err(e) => self.panel.error(format!("本机 CLI 连接未启用。{e}")),
                }
            }
            match Timer::start(app.waker()) {
                Ok(t) => self.timer = Some(t),
                Err(e) => self
                    .panel
                    .error(format!("无法启动提醒计时器。请重启 Chime。{e}")),
            }
        }
        let platform = self.platform.as_ref().unwrap();
        let tray = platform.tray_available();
        let events = platform.events();
        let from_tray = std::mem::take(&mut self.tray_start);
        if from_tray {
            app.close_window(Window::MAIN)
        }
        let mut show = !from_tray && app.reopened();
        let mut activation = None;
        self.quick.update(
            app,
            self.desk.data().preferences.quick_shortcut && !self.profile.is_demo(),
        );
        for event in events {
            match event {
                PlatformEvent::Quick(token) => {
                    app.open_window(quick_window(), quick_options());
                    app.focus_window_with_token(quick_window(), token.as_deref());
                }
                PlatformEvent::Quit => {
                    app.quit();
                    return;
                }
                PlatformEvent::ShowPet => {
                    if let Err(e) = self.set_pet(true) {
                        self.panel.error(e);
                        show = true;
                    }
                }
                PlatformEvent::OpenPanel(token) => {
                    show = true;
                    activation = token
                }
                PlatformEvent::NotificationClicked(id) => {
                    if id == market::SYSTEM_ID {
                        self.panel.show_market();
                    } else if let Some(slot) = briefing::Slot::from_id(&id) {
                        self.panel.show_brief(slot);
                    } else if id == verre::SYSTEM_ID {
                        self.panel.show_verre();
                    } else if id == "chime-codex" {
                        self.show_agent_activity();
                    } else {
                        self.panel.show_occurrence(id);
                    }
                    show = true
                }
            }
        }
        if show {
            app.open_window(Window::MAIN, panel_options());
            app.focus_window_with_token(Window::MAIN, activation.as_deref());
        }
        let panel_open = show || (!from_tray && app.windows().contains(&Window::MAIN));
        if !panel_open && !tray {
            self.through = false;
        }
        let visible = self.desk.data().preferences.show_pet || (!panel_open && !tray);
        let open = app.windows().contains(&pet());
        let on_screen =
            visible && (!open || app.is_window_visible(pet()) && !app.is_window_minimized(pet()));
        let selected = self
            .desk
            .data()
            .preferences
            .pet_pack
            .as_deref()
            .filter(|_| on_screen);
        self.sprites.tick(selected, app.waker());
        match (visible, open) {
            (true, false) => {
                let mut options = floating("Chime 桌宠", PET_W, PET_H);
                if let Some((x, y)) = self.pet_position {
                    options = options.position(x, y);
                }
                app.open_window(pet(), options);
            }
            (false, true) => app.close_window(pet()),
            _ => {}
        }
        let now = now_ms();
        #[cfg(unix)]
        if let Some(service) = &mut self.phone {
            if let Err(e) = service.poll() {
                self.phone = None;
                self.panel.error(e);
            }
        }
        if !self.profile.is_demo() {
            self.update_verre();
            self.background.update(&mut self.desk, app.waker(), now);
            #[cfg(unix)]
            if let Some(server) = &self.cli {
                if let Err(e) = server.drain(
                    &mut self.desk,
                    &mut self.market,
                    &self.background,
                    agent::ipc::Owner::Desktop,
                ) {
                    self.cli = None;
                    self.panel.error(e);
                }
            }
        }
        if let Err(e) = self.bookmarks.reconcile(self.desk.data()) {
            self.panel.error(e);
        }
        let brief_wake = self.check_brief(app, now);
        let price_wake = self.check_market(app, now);
        let alarm_wake = self.check_alarms(app, now);
        let deadlines = alarm_wake.into_iter().chain(price_wake).chain(brief_wake);
        #[cfg(unix)]
        let deadlines = deadlines.chain(self.update_codex(now));
        #[cfg(unix)]
        let deadlines = deadlines.chain(self.push.tick(self.desk.data(), now, app.waker()));
        if let Some(timer) = &self.timer {
            timer.arm(deadlines.min());
        }
        self.background.publish(&self.desk);
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.receive_shelf_drop(ui);
        if ui.window() == pet() {
            self.pet_ui(ui);
        } else if ui.window() == notice() {
            self.notice_ui(ui);
        } else if ui.window() == price_notice() {
            self.price_notice_ui(ui);
        } else if ui.window() == ui::brief::popup() {
            self.brief_popup(ui);
        } else if ui.window() == quick_window() {
            self.quick_ui(ui);
        } else {
            self.panel_ui(ui);
        }
    }
}

struct StartupError(String);
impl App for StartupError {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().gap(15).p(24).children(|ui| {
            ui.heading("无法打开工作区");
            ui.text(&self.0).selectable();
            ui.text("原文件已保留。请检查文件、目录权限和剩余空间，再重新启动。")
                .muted();
            if ui.button("退出").clicked() {
                ui.quit()
            }
        });
    }
}
fn launch() -> Result<Option<Chime>, String> {
    let profile = Profile::load()?;
    let start = commands::Start::parse(std::env::args_os().skip(1));
    let quick = start == commands::Start::Quick;
    let Some(instance) = platform::acquire_instance(&profile.dir, quick)? else {
        return Ok(None);
    };
    let owner = agent::ipc::wait_for_owner(&profile.dir)?;
    let desk = profile.open(now_ms())?;
    let mut app = Chime::new(desk, profile, Some(instance));
    app.quick.launch = quick;
    app.tray_start = start == commands::Start::Tray;
    app.owner = Some(owner);
    Ok(Some(app))
}
fn main() -> Result<(), cpui::Error> {
    match commands::handle() {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    match launch() {
        Ok(Some(app)) => cpui::run(
            panel_options()
                .visible(!app.quick.launch && !app.tray_start)
                .icon(default_pet()),
            app,
        ),
        Ok(None) => Ok(()),
        Err(e) => {
            eprintln!("{e}");
            cpui::run(options("Chime").size(470, 320), StartupError(e))
        }
    }
}
