//! Foreground process for a service manager. No window server, tray or user
//! session is required. It uses the same journal and CLI writer as the GUI.
use crate::{
    agent::ipc, background::Background, calendar::now_ms, market::Market, push::Push,
    workspace::Profile,
};
use cpui::Waker;
use std::{
    fs::File,
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    // No allocation, locking or I/O in the handler. The writer finishes any
    // in-progress commit and drops its CLI listener before releasing the lock.
    STOP.store(true, Ordering::Relaxed);
}

fn shutdown_signals() -> io::Result<()> {
    // SAFETY: POSIX sigaction accepts a zero-initialized structure with a
    // valid mask and an extern C handler that lives until this process exits.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = stop as *const () as libc::sighandler_t;
        if libc::sigemptyset(&mut action.sa_mask) != 0 {
            return Err(io::Error::last_os_error());
        }
        for signal in [libc::SIGTERM, libc::SIGINT] {
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

pub(crate) fn run(profile: Profile) -> Result<(), String> {
    shutdown_signals().map_err(|_| "无法监听后台服务退出信号")?;
    // Reserve the service slot even while the GUI owns the actual writer.
    let _lease = ipc::service_lease(&profile.dir)?;
    let intent = ipc::intent_file(&profile.dir)?;
    while !STOP.load(Ordering::Relaxed) {
        if ipc::foreground_requested(&intent)? {
            // Never wait on a GUI while holding the writer. The OS releases
            // the intent lock even after a crash or a forced logout.
            thread::sleep(Duration::from_millis(500));
        } else if let Some(owner) = ipc::claim(&profile.dir)? {
            serve(&profile, &owner, &intent)?;
        } else {
            // A short-lived CLI or an older desktop may own the writer.
            thread::sleep(Duration::from_millis(250));
        }
    }
    Ok(())
}

fn serve(profile: &Profile, owner: &File, intent: &File) -> Result<(), String> {
    let mut desk = profile.open(now_ms())?;
    let (tx, rx) = mpsc::sync_channel(1);
    let wake = Waker::new(move || {
        let _ = tx.try_send(());
    });
    let server = ipc::Server::start(owner, wake.clone())
        .map_err(|e| format!("无法启动本机 CLI 连接。{e}"))?;
    let mut background = Background::default();
    let mut market = Market::new(&profile.dir);
    let mut push = Push::load(profile);
    while !STOP.load(Ordering::Relaxed) && !ipc::foreground_requested(intent)? {
        background.update(&mut desk, wake.clone(), now_ms());
        server.drain(&mut desk, &mut market, &background, ipc::Owner::Headless)?;
        let now = now_ms();
        let (notice, price_wake) = market.tick(&mut desk, &mut background, wake.clone(), now);
        if let Some(n) = notice {
            push.prices(desk.data(), &n, now);
        }
        let push_wake = push.tick(desk.data(), now, wake.clone());
        background.publish(&desk);

        // The timeout bounds signal latency even with no active watches.
        let next = price_wake
            .into_iter()
            .chain(push_wake)
            .min()
            .unwrap_or(i64::MAX);
        let delay = next.saturating_sub(now_ms()).clamp(0, 1000);
        let _ = rx.recv_timeout(Duration::from_millis(delay as u64));
    }
    Ok(())
}
