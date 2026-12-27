//! One interruptible wait. No window needs to repaint to deliver an alarm.
use crate::calendar::now_ms;
use cpui::Waker;
use std::{
    cell::Cell,
    io,
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

/// Re-read wall time after suspend or a clock correction. With no reminders
/// the receiver blocks indefinitely, including while only the tray is visible.
fn delay(due: i64, now: i64) -> Duration {
    Duration::from_millis(due.saturating_sub(now).clamp(0, 30_000) as u64)
}

pub struct Timer {
    commands: Sender<Option<i64>>,
    last: Cell<Option<i64>>,
}
impl Timer {
    pub fn start(waker: Waker) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("chime-timer".into())
            .spawn(move || {
                let mut deadline = None;
                loop {
                    match deadline {
                        None => match rx.recv() {
                            Ok(next) => deadline = next,
                            Err(_) => break,
                        },
                        Some(due) => {
                            let wait = delay(due, now_ms());
                            if wait.is_zero() {
                                deadline = None;
                                waker.wake();
                                continue;
                            }
                            match rx.recv_timeout(wait) {
                                Ok(next) => deadline = next,
                                Err(RecvTimeoutError::Timeout) => {}
                                Err(RecvTimeoutError::Disconnected) => break,
                            }
                        }
                    }
                }
            })?;
        Ok(Self::with_sender(tx))
    }

    fn with_sender(commands: Sender<Option<i64>>) -> Self {
        Self {
            commands,
            last: Cell::new(None),
        }
    }
    pub fn arm(&self, next: Option<i64>) {
        // Redrawing the pet is unrelated to alarms. Keep an unchanged timer
        // asleep and re-arm deadlines already consumed by the worker.
        if self.last.replace(next) != next || next.is_some_and(|at| at <= now_ms()) {
            let _ = self.commands.send(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sleeping_timer_can_be_moved_forward_cancelled_and_rearmed() {
        let (tx, rx) = std::sync::mpsc::channel();
        let timer = Timer::start(Waker::new(move || {
            let _ = tx.send(());
        }))
        .unwrap();
        timer.arm(Some(now_ms() + 120_000));
        timer.arm(Some(now_ms() - 1));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(rx.try_recv().is_err());
        timer.arm(Some(now_ms() + 60_000));
        timer.arm(None);
        assert!(rx.recv_timeout(Duration::from_millis(15)).is_err());
        timer.arm(Some(now_ms() + 10));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(timer);
        assert!(rx.recv().is_err());
    }

    #[test]
    fn animation_frames_do_not_wake_a_timer_with_the_same_deadline() {
        let (tx, rx) = mpsc::channel();
        let timer = Timer::with_sender(tx);
        let at = now_ms() + 90_000;
        timer.arm(None);
        timer.arm(Some(at));
        for _ in 0..100 {
            timer.arm(Some(at));
        }
        timer.arm(None);
        timer.arm(None);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![Some(at), None]);
    }

    #[test]
    fn long_sleeps_recheck_the_wall_clock_but_past_alarms_never_underflow() {
        assert_eq!(delay(500, 100), Duration::from_millis(400));
        assert_eq!(delay(i64::MIN, 10), Duration::ZERO);
        assert!(delay(i64::MAX, 10) <= Duration::from_secs(30));
    }
}
