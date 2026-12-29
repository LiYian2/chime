//! Headless commands for pairing and connecting an analysis machine. The SSH
//! helper is separated before opening any profile or initializing CPUI.
use crate::{agent, bridge, calendar::now_ms, replica::SyncConfig, workspace::Profile};
use std::{env, ffi::OsString, path::Path};

const HELP:&str="Chime · 两台桌面之间同步\n\n  --sync-host GROUP           让此 Ubuntu 设备接收同步\n  --sync-ssh ALIAS GROUP      用系统 SSH 别名连接 Ubuntu\n  --sync-relay ALIAS GROUP    通过独立中转同步，服务器明文存储变更\n  --sync-once                 使用已保存的设置交换一次\n  --sync-off                  暂停本机同步，保留数据\n  --import-rules FILE         从 v1 文件导入价位，源文件保持原样\n\n以上同步管理操作请先退出对应的桌面端。\n\n  --version                   显示版本，不读取本机工作区\n  --tray                      首次启动时收起面板，保留托盘与桌宠偏好\n  --quick                     唤起一行速记窗口\n  --phone                     前台运行本机手机连接（macOS / Ubuntu）\n  cli help                    列出 Agent 可调用的操作\n  cli todo.list               输出待办 JSON\n  cli -                       从标准输入读取一条 JSON 请求\n\n通用选项 --data-dir PATH 可放在命令之前。macOS、Ubuntu 运行桌面端时也支持 cli。";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    Panel,
    Tray,
    Quick,
}
impl Start {
    pub fn parse(mut args: impl Iterator<Item = OsString>) -> Self {
        let mut mode = Self::Panel;
        while let Some(arg) = args.next() {
            if arg == "--data-dir" {
                args.next();
            } else if arg == "--quick" {
                return Self::Quick;
            } else if arg == "--tray" {
                mode = Self::Tray
            }
        }
        mode
    }
}

pub fn handle() -> Result<bool, String> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    #[cfg(unix)]
    if args.first().is_some_and(|v| v == "--codex-hook")
        || (args.first().is_some_and(|v| v == "--data-dir")
            && args.get(2).is_some_and(|v| v == "--codex-hook"))
    {
        // Hook output is part of Codex's control protocol. Even on failure
        // return no output, and never acquire the workspace writer.
        if args == ["--codex-hook"]
            || matches!(args.as_slice(), [opt, path, cmd] if opt=="--data-dir" && !path.is_empty() && cmd=="--codex-hook")
        {
            if let Ok(profile) = Profile::load() {
                crate::codex_hook::forward(&profile.dir);
            }
        }
        return Ok(true);
    }
    if args == ["--version"] {
        println!("Chime {}", env!("CARGO_PKG_VERSION"));
        return Ok(true);
    }
    if agent::cli::handle(&args) {
        return Ok(true);
    }
    if args == ["--sync-stdio"] {
        bridge::serve()?;
        return Ok(true);
    }
    if !args.iter().any(|a| {
        a.to_string_lossy().starts_with("--sync-")
            || a == "--import-rules"
            || a == "--phone"
            || a.to_string_lossy().starts_with("--monitor")
            || a == "--help"
    }) {
        return Ok(false);
    }
    let mut options = vec![];
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--data-dir" {
            if args
                .next()
                .is_none_or(|p| p.is_empty() || p.to_string_lossy().starts_with("--"))
            {
                return Err(HELP.into());
            }
        } else {
            options.push(arg);
        }
    }
    let text = |s: &OsString| {
        s.to_str()
            .ok_or("参数需要使用 UTF-8 文本")
            .map(str::to_owned)
    };
    let mut import = None;
    let change = match options.as_slice() {
        [arg] if arg == "--help" => {
            println!("{HELP}");
            #[cfg(unix)]
            println!("  --codex-hook                转发本机 Codex 事件状态，不返回决定");
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            println!("  --monitor                   无界面持续盯盘与同步，打开桌面时自动让位");
            return Ok(true);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        [arg] if arg == "--monitor" => {
            crate::monitor::run(Profile::load()?)?;
            return Ok(true);
        }
        #[cfg(unix)]
        [arg] if arg == "--phone" => {
            let profile = Profile::load()?;
            if profile.is_demo() {
                return Err("演示模式不支持手机连接".into());
            }
            crate::phone::foreground(&profile.dir)?;
            return Ok(true);
        }
        [arg] if arg == "--sync-once" => None,
        [arg] if arg == "--sync-off" => Some(SyncConfig::Off),
        [arg, room] if arg == "--sync-host" => Some(SyncConfig::host(&text(room)?)),
        [arg, alias, room] if arg == "--sync-relay" => {
            Some(SyncConfig::relay(&text(alias)?, &text(room)?))
        }
        [arg, alias, room] if arg == "--sync-ssh" => {
            Some(SyncConfig::ssh(&text(alias)?, &text(room)?))
        }
        [arg, path] if arg == "--import-rules" => {
            import = Some(Path::new(path));
            None
        }
        _ => return Err(HELP.into()),
    };
    if let Some(mode) = &change {
        mode.validate()?;
    }
    let profile = Profile::load()?;
    if profile.is_demo() {
        return Err("演示工作区不支持同步".into());
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let _instance = agent::ipc::wait_for_owner(&profile.dir)?;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let Some(_instance) = agent::ipc::claim(&profile.dir)?
    else {
        return Err("该工作区正在使用。请在设置里同步，或退出 Chime 后再操作。".into());
    };
    let mut desk = profile.open(now_ms())?;
    if let Some(mode) = change {
        desk.configure(mode)?;
    }
    if let Some(path) = import {
        desk.import_rules(path)?;
        println!("已在本机合并价位规则，保留原始文件。");
    }
    if desk.data().sync == SyncConfig::Off {
        if options[0] == "--sync-once" {
            return Err("尚未启用同步".into());
        }
        println!("本机同步已关闭。");
        return Ok(true);
    }
    let r = bridge::once(&mut desk)?;
    println!(
        "已发送 {} 条，接收 {} 条。{}",
        r.sent,
        r.received,
        r.description()
    );
    Ok(true)
}
