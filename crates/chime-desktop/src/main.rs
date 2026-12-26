use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use chime_core::{
    discover_petdex_packs, format_price, merge_envelopes, normalize_symbol, AlertDirection,
    AlertRepeatPolicy, LocalFileSyncTransport, PetPack, StockAlertRecord, SyncEnvelope,
    SyncTransport, TodoPriority, TodoRecord, TodoSource, TodoStepRecord,
};
use cpui::{App, AppControl, Bitmap, IconName, Options, Ui, Window};

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppTab {
    Todos,
    Alerts,
    SyncAndPet,
}

struct ChimeApp {
    tab: AppTab,
    device_id: String,
    sync_path: PathBuf,
    envelope: SyncEnvelope,
    new_todo_title: String,
    last_status: String,
    pet_locked: bool,
    pet_pos: Option<(f32, f32)>,
    close_pet_requested: bool,
    pet_bitmap: Option<Bitmap>,
    discovered_pets: Vec<PetPack>,
}

impl ChimeApp {
    fn pet_window() -> Window {
        Window::named("pet")
    }

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }

    fn home_dir() -> Option<PathBuf> {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
    }

    fn default_sync_path() -> PathBuf {
        if let Ok(explicit) = std::env::var("CHIME_SYNC_PATH") {
            let trimmed = explicit.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if cfg!(target_os = "macos") {
            if let Some(home) = Self::home_dir() {
                return home.join("Library/Application Support/chime/sync_state.json");
            }
        } else if cfg!(target_os = "windows") {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                return PathBuf::from(appdata).join("chime").join("sync_state.json");
            }
        } else {
            if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
                return PathBuf::from(xdg).join("chime/sync_state.json");
            }
            if let Some(home) = Self::home_dir() {
                return home.join(".local/share/chime/sync_state.json");
            }
        }
        PathBuf::from("sync_state.json")
    }

    fn load_optional_pet_bitmap() -> Option<Bitmap> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(explicit) = std::env::var("CHIME_PET_PNG") {
            if !explicit.trim().is_empty() {
                candidates.push(PathBuf::from(explicit));
            }
        }
        candidates.push(PathBuf::from("assets/pet_idle.png"));
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(bitmap) = Bitmap::from_png(&bytes) {
                    return Some(bitmap);
                }
            }
        }
        None
    }

    fn pet_roots() -> Vec<PathBuf> {
        let Some(home) = Self::home_dir() else {
            return Vec::new();
        };
        vec![home.join(".petdex/pets"), home.join(".codex/pets")]
    }

    fn init() -> Self {
        let now = Self::now_ms();
        let device_id = std::env::var("CHIME_DEVICE_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("desktop-{}", std::env::consts::OS));
        let sync_path = Self::default_sync_path();

        let mut env = SyncEnvelope::new(&device_id, now);
        env.todos.push(TodoRecord {
            id: "todo-welcome".into(),
            title: "Try Chime cross-device sync & IME input".into(),
            notes: "Shared schema lives in chime-core so desktop, analysis scripts, and mobile PWA stay aligned.".into(),
            deadline_ms: Some(now + 3 * 3600 * 1000),
            remind_at_ms: None,
            priority: TodoPriority::High,
            is_pinned: true,
            is_completed: false,
            snoozed_count: 0,
            source: TodoSource::Manual,
            linked_alert_id: Some("alert-510300".into()),
            steps: vec![
                TodoStepRecord {
                    id: "step-1".into(),
                    title: "Open the floating transparent pet overlay".into(),
                    is_done: false,
                    note: String::new(),
                    updated_at_ms: now,
                    updated_by: device_id.clone(),
                    deleted: false,
                },
                TodoStepRecord {
                    id: "step-2".into(),
                    title: "Simulate a remote target-price push for 510300 / 159915".into(),
                    is_done: false,
                    note: String::new(),
                    updated_at_ms: now,
                    updated_by: device_id.clone(),
                    deleted: false,
                },
            ],
            updated_at_ms: now,
            updated_by: device_id.clone(),
            deleted: false,
        });

        env.stock_alerts.push(StockAlertRecord {
            id: "alert-510300".into(),
            code: "510300".into(),
            market_symbol: normalize_symbol("510300"),
            name: "CSI 300 ETF".into(),
            direction: AlertDirection::BuyBelow,
            target_price: 3.950,
            buffer_percent: 1.5,
            planned_qty: "5000 shares".into(),
            thesis: "Support pullback entry".into(),
            tags: vec!["ETF".into()],
            analysis_source: "analysis-node".into(),
            expires_at_ms: None,
            repeat_policy: AlertRepeatPolicy::Every30Min,
            is_enabled: true,
            triggered_at_ms: None,
            acknowledged_at_ms: None,
            last_price: Some(3.978),
            last_quote_at_ms: Some(now),
            updated_at_ms: now,
            updated_by: "analysis-node".into(),
            deleted: false,
        });

        let transport = LocalFileSyncTransport::new(&sync_path);
        let status = if let Ok(Some(remote)) = transport.pull() {
            let (merged, stats) = merge_envelopes(&env, &remote, &device_id, now);
            env = merged;
            format!(
                "已合并远端：待办 +{}，目标价 +{}",
                stats.todos_added, stats.alerts_added
            )
        } else {
            "就绪：点击「立即同步」生成共享文件".into()
        };

        let pet_bitmap = Self::load_optional_pet_bitmap();
        let discovered_pets = discover_petdex_packs(&Self::pet_roots());

        Self {
            tab: AppTab::Todos,
            device_id,
            sync_path,
            envelope: env,
            new_todo_title: String::new(),
            last_status: status,
            pet_locked: false,
            pet_pos: None,
            close_pet_requested: false,
            pet_bitmap,
            discovered_pets,
        }
    }

    fn sync_now(&mut self) {
        let now = Self::now_ms();
        let transport = LocalFileSyncTransport::new(&self.sync_path);
        let mut status = match transport.pull() {
            Ok(Some(remote)) => {
                let (merged, stats) =
                    merge_envelopes(&self.envelope, &remote, &self.device_id, now);
                self.envelope = merged;
                format!(
                    "已同步：待办 +{} / 更新 {}，目标价 +{} / 更新 {}",
                    stats.todos_added,
                    stats.todos_updated,
                    stats.alerts_added,
                    stats.alerts_updated
                )
            }
            Ok(None) => "已创建共享同步文件 sync_state.json".into(),
            Err(e) => format!("读取远端失败：{e}"),
        };
        if let Err(e) = transport.push(&self.envelope) {
            status = format!("写入同步文件失败：{e}");
        }
        self.last_status = status;
    }

    fn simulate_remote_push(&mut self) {
        let now = Self::now_ms();
        let mut remote = SyncEnvelope::new("analysis-node", now);
        remote.stock_alerts.push(StockAlertRecord {
            id: "alert-159915".into(),
            code: "159915".into(),
            market_symbol: normalize_symbol("159915"),
            name: "ChiNext ETF".into(),
            direction: AlertDirection::BuyBelow,
            target_price: 2.150,
            buffer_percent: 1.0,
            planned_qty: "10000 shares".into(),
            thesis: "Retest prior swing low".into(),
            tags: vec!["ETF".into(), "sync".into()],
            analysis_source: "analysis-node".into(),
            expires_at_ms: None,
            repeat_policy: AlertRepeatPolicy::DailyOnce,
            is_enabled: true,
            triggered_at_ms: Some(now),
            acknowledged_at_ms: None,
            last_price: Some(2.148),
            last_quote_at_ms: Some(now),
            updated_at_ms: now,
            updated_by: "analysis-node".into(),
            deleted: false,
        });
        let (merged, stats) = merge_envelopes(&self.envelope, &remote, &self.device_id, now);
        self.envelope = merged;
        let _ = LocalFileSyncTransport::new(&self.sync_path).push(&self.envelope);
        self.last_status = format!(
            "已模拟远端推送 159915（新增 {} / 更新 {}）",
            stats.alerts_added, stats.alerts_updated
        );
        self.tab = AppTab::Alerts;
    }

    fn pending_alert_count(&self) -> usize {
        self.envelope
            .stock_alerts
            .iter()
            .filter(|a| {
                !a.deleted
                    && a.is_enabled
                    && a.triggered_at_ms.is_some()
                    && a.acknowledged_at_ms.is_none()
            })
            .count()
    }

    fn pending_todo_count(&self) -> usize {
        self.envelope
            .todos
            .iter()
            .filter(|t| !t.deleted && !t.is_completed)
            .count()
    }

    fn open_pet_window(&mut self, ui: &mut Ui<'_>) {
        let mut opts = Options::new("Chime Pet")
            .size(180, 210)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .always_on_top(true)
            .focused(false)
            .skip_taskbar(true);
        if let Some((x, y)) = self.pet_pos {
            opts = opts.position(x, y);
        }
        ui.open_window(Self::pet_window(), opts);
    }

    fn render_pet_overlay(&mut self, ui: &mut Ui<'_>) {
        ui.set_click_through(self.pet_locked);
        self.pet_pos = ui.window_position().or(self.pet_pos);

        let todo_count = self.pending_todo_count();
        let alert_count = self.pending_alert_count();

        ui.column()
            .fill()
            .items_center()
            .justify_end()
            .gap(4)
            .p(6)
            .drag_window()
            .children(|ui| {
                ui.row().gap(4).items_center().children(|ui| {
                    if alert_count > 0 {
                        ui.badge(format!("到价 {alert_count}")).danger();
                    }
                    if todo_count > 0 {
                        ui.badge(format!("待办 {todo_count}")).primary();
                    }
                    if !self.pet_locked
                        && ui
                            .button("Close")
                            .icon(IconName::Close)
                            .icon_only()
                            .small()
                            .ghost()
                            .clicked()
                    {
                        ui.close_window();
                    }
                });

                if let Some(bitmap) = &self.pet_bitmap {
                    ui.image(bitmap).w(148).h(148);
                } else {
                    ui.card().p(14).gap(4).items_center().children(|ui| {
                        ui.text("Chime");
                        ui.text("设置 CHIME_PET_PNG").muted();
                    });
                }
            });
    }

    fn render_main(&mut self, ui: &mut Ui<'_>) {
        let pet_open = ui.is_window_open(Self::pet_window());

        ui.column().fill().p(16).gap(12).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.column().gap(2).children(|ui| {
                    ui.heading("Chime · CPUI Desktop");
                    ui.text(format_args!("设备 {} · Sync Schema v1", self.device_id))
                        .muted();
                });
                ui.spacer();
                if ui
                    .button(if pet_open {
                        "收起桌宠"
                    } else {
                        "召唤桌宠"
                    })
                    .primary()
                    .small()
                    .clicked()
                {
                    if pet_open {
                        self.close_pet_requested = true;
                    } else {
                        self.open_pet_window(ui);
                    }
                }
            });

            let tabs = [
                (AppTab::Todos, "待办同步"),
                (AppTab::Alerts, "目标价同步"),
                (AppTab::SyncAndPet, "跨端与桌宠"),
            ];
            ui.tabs(&mut self.tab, &tabs);

            match self.tab {
                AppTab::Todos => self.render_todos_tab(ui),
                AppTab::Alerts => self.render_alerts_tab(ui),
                AppTab::SyncAndPet => self.render_sync_tab(ui),
            }

            ui.spacer();
            ui.separator();
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(self.last_status.as_str()).muted();
                ui.spacer();
                if ui.button("立即同步").small().clicked() {
                    self.sync_now();
                }
            });
        });
    }

    fn render_todos_tab(&mut self, ui: &mut Ui<'_>) {
        ui.row().w_fill().gap(8).children(|ui| {
            let submitted = ui
                .text_input(&mut self.new_todo_title)
                .placeholder("输入新待办（支持中文输入法）")
                .w_fill()
                .submitted();
            if (ui.button("添加").small().clicked() || submitted)
                && !self.new_todo_title.trim().is_empty()
            {
                let now = Self::now_ms();
                let title = self.new_todo_title.trim().to_string();
                self.new_todo_title.clear();
                self.envelope.todos.insert(
                    0,
                    TodoRecord {
                        id: format!("todo-{now}"),
                        title,
                        notes: String::new(),
                        deadline_ms: None,
                        remind_at_ms: None,
                        priority: TodoPriority::Normal,
                        is_pinned: false,
                        is_completed: false,
                        snoozed_count: 0,
                        source: TodoSource::Manual,
                        linked_alert_id: None,
                        steps: Vec::new(),
                        updated_at_ms: now,
                        updated_by: self.device_id.clone(),
                        deleted: false,
                    },
                );
                self.last_status = "已新增待办，记得点「立即同步」写入共享文件".into();
            }
        });

        ui.scroll().w_fill().gap(8).children(|ui| {
            let now = Self::now_ms();
            let device = self.device_id.clone();
            for todo in &mut self.envelope.todos {
                if todo.deleted {
                    continue;
                }
                ui.key(todo.id.as_str(), |ui| {
                    ui.card().w_fill().p(10).gap(6).children(|ui| {
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            let prev = todo.is_completed;
                            ui.checkbox(&mut todo.is_completed, todo.title.as_str());
                            if todo.is_completed != prev {
                                todo.updated_at_ms = now;
                                todo.updated_by = device.clone();
                            }
                            ui.spacer();
                            if todo.priority == TodoPriority::High {
                                ui.badge("重要").danger();
                            }
                        });

                        if !todo.steps.is_empty() {
                            let done = todo.steps.iter().filter(|s| s.is_done).count();
                            ui.progress(done as f64 / todo.steps.len() as f64).w_fill();
                            for step in &mut todo.steps {
                                let prev = step.is_done;
                                ui.checkbox(&mut step.is_done, step.title.as_str());
                                if step.is_done != prev {
                                    step.updated_at_ms = now;
                                    step.updated_by = device.clone();
                                }
                            }
                        }
                    });
                });
            }
        });
    }

    fn render_alerts_tab(&mut self, ui: &mut Ui<'_>) {
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text("来自本机与分析机的 A股 / ETF 目标价").muted();
            ui.spacer();
            if ui.button("模拟分析机推送 ETF").small().clicked() {
                self.simulate_remote_push();
            }
        });

        ui.scroll().w_fill().gap(8).children(|ui| {
            let now = Self::now_ms();
            let device = self.device_id.clone();
            for alert in &mut self.envelope.stock_alerts {
                if alert.deleted {
                    continue;
                }
                let price_str = format_price(alert.target_price, &alert.code);
                let dir_label = match alert.direction {
                    AlertDirection::BuyBelow => "低吸 ≤",
                    AlertDirection::SellAbove => "高抛 ≥",
                };
                let is_triggered =
                    alert.triggered_at_ms.is_some() && alert.acknowledged_at_ms.is_none();

                ui.key(alert.id.as_str(), |ui| {
                    ui.card().w_fill().p(10).gap(4).children(|ui| {
                        ui.row().w_fill().items_center().gap(6).children(|ui| {
                            ui.text(format_args!("{} ({})", alert.name, alert.code));
                            if is_triggered {
                                ui.badge("已到价!").danger();
                            }
                            ui.spacer();
                            ui.text(format_args!("{dir_label} ¥{price_str}")).mono();
                        });
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.text(format_args!(
                                "来源: {} · {} · {}",
                                alert.analysis_source, alert.planned_qty, alert.thesis
                            ))
                            .muted();
                            ui.spacer();
                            if is_triggered && ui.button("已挂单").small().primary().clicked() {
                                alert.acknowledged_at_ms = Some(now);
                                alert.updated_at_ms = now;
                                alert.updated_by = device.clone();
                                self.last_status = format!("已确认 {} 挂单状态", alert.code);
                            }
                        });
                    });
                });
            }
        });
    }

    fn render_sync_tab(&mut self, ui: &mut Ui<'_>) {
        ui.card().w_fill().p(12).gap(8).children(|ui| {
            ui.text("悬浮透明桌宠");
            ui.switch(&mut self.pet_locked, "鼠标穿透锁定（click_through）");
            ui.text("可通过环境变量 CHIME_PET_PNG 指定自定义透明底 PNG。")
                .muted();
        });

        ui.card().w_fill().p(12).gap(6).children(|ui| {
            ui.text("共享同步文件（CHIME_SYNC_PATH 可覆盖）");
            ui.text(self.sync_path.to_string_lossy()).mono().muted();
            ui.text("可将此路径放入 iCloud Drive / Syncthing / Dropbox 实现跨设备同步。")
                .muted();
        });

        ui.card().w_fill().p(12).gap(6).children(|ui| {
            ui.text(format_args!(
                "已发现本机 Petdex / Codex 角色包：{} 个",
                self.discovered_pets.len()
            ));
            for pack in &self.discovered_pets {
                ui.text(format_args!("• {} ({})", pack.display_name, pack.id))
                    .muted();
            }
        });
    }
}

impl App for ChimeApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.close_pet_requested {
            self.close_pet_requested = false;
            app.close_window(Self::pet_window());
        }
        if app.windows().is_empty() {
            app.quit();
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        if ui.window() == Self::pet_window() {
            self.render_pet_overlay(ui);
        } else {
            self.render_main(ui);
        }
    }
}

fn main() -> Result<(), cpui::Error> {
    let app = ChimeApp::init();
    cpui::run(Options::new("Chime").size(460, 560), app)
}
