//! Native callbacks wake CPUI. Only the app decides what to show or hide.
use std::ffi::OsString;
use std::path::Path;

use cpui::{Bitmap, Waker};
use cpui_desktop::{Acquired, SingleInstance, Tray, TrayEvent, TrayItem, TrayMenu};
use cpui_notify::{Error as NotifyError, Notification, Notifications, Permission};

const APP_ID: &str = "io.github.liyian2.chime";

/// Claim the data directory before loading records. A second launch opens the
/// existing panel, but a separate CHIME_DATA_DIR still runs independently.
pub fn acquire_instance(data_dir: &Path, quick: bool) -> Result<Option<SingleInstance>, String> {
    let profile = crate::workspace::create_profile_dir(data_dir)
        .and_then(|()| data_dir.canonicalize())
        .map_err(|error| format!("无法访问 Chime 数据目录。{error}"))?;
    // CPUI hashes the name itself. Preserve non-UTF-8 paths as distinct names.
    let id = format!("{APP_ID}:{profile:?}");
    let args = quick.then(|| OsString::from("--quick"));
    match SingleInstance::acquire_with(&id, args) {
        Ok(Acquired::Held(instance)) => Ok(Some(instance)),
        Ok(Acquired::Forwarded) => Ok(None),
        Err(error) => Err(format!("无法确认 Chime 是否已在运行。{error}")),
    }
}

pub struct Platform {
    instance: Option<SingleInstance>,
    tray: Option<Tray>,
    notifications: Result<Notifications, NotifyError>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum PlatformEvent {
    OpenPanel(Option<String>),
    Quick(Option<String>),
    ShowPet,
    NotificationClicked(String),
    Quit,
}

fn tray_action(event: TrayEvent) -> Option<PlatformEvent> {
    match event {
        TrayEvent::Clicked => Some(PlatformEvent::OpenPanel(None)),
        TrayEvent::Menu(id) if id == "open" => Some(PlatformEvent::OpenPanel(None)),
        TrayEvent::Menu(id) if id == "quick" => Some(PlatformEvent::Quick(None)),
        TrayEvent::Menu(id) if id == "pet" => Some(PlatformEvent::ShowPet),
        TrayEvent::Menu(id) if id == "quit" => Some(PlatformEvent::Quit),
        _ => None,
    }
}

impl Platform {
    /// Create once in App::update on the UI thread. Connecting to the
    /// notification center checks permission without requesting it.
    pub fn new(waker: Waker, instance: Option<SingleInstance>) -> Self {
        if let Some(instance) = &instance {
            instance.wake_with(waker.clone());
        }
        let tray = Tray::new(APP_ID, &bell_icon()).ok();
        if let Some(tray) = &tray {
            tray.wake_with(waker.clone());
            tray.set_tooltip("Chime");
            tray.set_menu(
                &TrayMenu::new()
                    .item(TrayItem::new("open", "打开主面板"))
                    .item(TrayItem::new("quick", "一行速记"))
                    .item(TrayItem::new("pet", "显示桌宠"))
                    .separator()
                    .item(TrayItem::new("quit", "退出")),
            );
        }
        Self {
            instance,
            tray,
            notifications: Notifications::new("Chime", waker),
        }
    }

    pub fn tray_available(&self) -> bool {
        self.tray.is_some()
    }

    pub fn events(&self) -> Vec<PlatformEvent> {
        let mut events = Vec::new();
        if let Some(instance) = &self.instance {
            events.extend(instance.activations().map(|activation| {
                let token = activation.activation_token().map(str::to_owned);
                if activation.args() == ["--quick"] {
                    PlatformEvent::Quick(token)
                } else {
                    PlatformEvent::OpenPanel(token)
                }
            }));
        }
        if let Some(tray) = &self.tray {
            events.extend(tray.events().filter_map(tray_action));
        }
        if let Ok(center) = &self.notifications {
            events.extend(
                center
                    .clicked()
                    .into_iter()
                    .map(PlatformEvent::NotificationClicked),
            );
        }
        events
    }

    pub fn notification_status(&self) -> &'static str {
        match &self.notifications {
            Ok(center) => allow_delivery(center.permission())
                .err()
                .unwrap_or("系统通知已授权"),
            Err(error) => notification_error(error),
        }
    }

    /// Call only in response to an explicit opt-in. The waker reports the
    /// user's decision asynchronously on macOS.
    pub fn request_permission(&self) -> Result<(), String> {
        let center = self.notifications.as_ref().map_err(notification_error)?;
        match center.permission() {
            Permission::Granted => Ok(()),
            Permission::Undetermined => {
                center.request_permission();
                Ok(())
            }
            _ => Err(notification_error(&NotifyError::Denied).into()),
        }
    }

    pub fn notify(&self, key: &str, title: &str, body: &str) -> Result<(), String> {
        let center = self.notifications.as_ref().map_err(notification_error)?;
        // CPUI would otherwise request permission on the first send.
        allow_delivery(center.permission())?;
        let notice = Notification::new(title)
            .body(body)
            .silent(true)
            .show_in_front(true);
        center
            .send(key, notice)
            .map_err(|error| notification_error(&error).into())
    }

    pub fn clear(&self, key: &str) {
        if let Ok(center) = &self.notifications {
            center.remove(key);
        }
    }
}

fn allow_delivery(permission: Permission) -> Result<(), &'static str> {
    match permission {
        Permission::Granted => Ok(()),
        Permission::Denied => Err(notification_error(&NotifyError::Denied)),
        _ => Err("系统通知尚未授权"),
    }
}

fn notification_error(error: &NotifyError) -> &'static str {
    match error {
        NotifyError::NotBundled => "请从 Chime.app 启动以使用系统通知",
        NotifyError::Unsupported => "此平台不支持系统通知",
        NotifyError::Denied => "请在系统设置中允许 Chime 通知，然后重启 Chime",
        NotifyError::Unavailable(_) => "系统通知服务不可用",
        _ => "系统通知发送失败",
    }
}

/// Draw a small outlined bell at 4× the 18 pt menu bar size. CPUI treats an
/// all-black image as a macOS template. Other trays get a single midtone.
fn bell_icon() -> Bitmap {
    const SIZE: u32 = 72;
    let color = if cfg!(target_os = "macos") {
        [0, 0, 0]
    } else {
        [30, 143, 133]
    };
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for row in 0..SIZE {
        for column in 0..SIZE {
            let x = ((column as f32 + 0.5) / 4.0 - 9.0).abs();
            let y = (row as f32 + 0.5) / 4.0;
            let radius = x.hypot((7.0 - y).max(0.0)) - 0.13 * (y - 8.5).max(0.0).powi(2);
            let shell = y <= 12.6 && (3.45..=5.05).contains(&radius);
            let rim = (x - 6.3).max(0.0).hypot(y - 12.6) <= 0.9;
            let knob = x.hypot(y - 2.1) <= 1.2;
            let clapper = y >= 14.4 && x.hypot(y - 14.4) <= 2.1;
            rgba.extend_from_slice(&color);
            rgba.push(if shell || rim || knob || clapper {
                255
            } else {
                0
            });
        }
    }
    Bitmap::from_rgba(SIZE, SIZE, rgba).expect("one RGBA pixel per sample")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_desktop_services_leave_local_reminders_usable() {
        for (error, hint) in [
            (NotifyError::NotBundled, "Chime.app"),
            (NotifyError::Unsupported, "不支持"),
            (NotifyError::Unavailable("dbus".into()), "不可用"),
            (NotifyError::Denied, "系统设置"),
        ] {
            let platform = Platform {
                instance: None,
                tray: None,
                notifications: Err(error),
            };
            assert!(!platform.tray_available());
            assert!(platform.events().is_empty());
            assert!(platform.notification_status().contains(hint));
            assert!(platform.request_permission().unwrap_err().contains(hint));
            assert!(platform
                .notify("id", "提醒", "查看排队")
                .unwrap_err()
                .contains(hint));
            platform.clear("id");
        }
    }

    #[test]
    fn only_a_granted_permission_can_send_without_an_authorization_prompt() {
        assert!(allow_delivery(Permission::Granted).is_ok());
        assert!(allow_delivery(Permission::Undetermined).is_err());
        assert!(allow_delivery(Permission::Denied).is_err());
    }

    #[test]
    fn bell_has_a_transparent_margin_and_enough_pixels_for_retina() {
        let icon = bell_icon();
        let (width, height) = icon.size();
        assert_eq!(width, height);
        assert!(width >= 64);
        let pixels = icon.rgba().as_chunks::<4>().0;
        assert!(pixels.iter().any(|pixel| pixel[3] == 255));
        for (index, pixel) in pixels.iter().enumerate() {
            let (x, y) = (index as u32 % width, index as u32 / width);
            if x == 0 || y == 0 || x == width - 1 || y == height - 1 {
                assert_eq!(pixel[3], 0);
            }
            if cfg!(target_os = "macos") {
                assert_eq!(&pixel[..3], &[0, 0, 0]);
            }
        }
    }

    #[test]
    fn tray_actions_open_the_requested_view_and_ignore_unknown_commands() {
        let events = [
            TrayEvent::Clicked,
            TrayEvent::Menu("open".into()),
            TrayEvent::Menu("quick".into()),
            TrayEvent::Menu("pet".into()),
            TrayEvent::Menu("unknown".into()),
            TrayEvent::Menu("quit".into()),
        ];
        let actions: Vec<_> = events.into_iter().filter_map(tray_action).collect();
        assert_eq!(
            actions,
            [
                PlatformEvent::OpenPanel(None),
                PlatformEvent::OpenPanel(None),
                PlatformEvent::Quick(None),
                PlatformEvent::ShowPet,
                PlatformEvent::Quit,
            ]
        );
    }
}
