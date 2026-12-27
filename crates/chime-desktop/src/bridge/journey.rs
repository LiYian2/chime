//! The same scenario runs in CI on an isolated filesystem and, on request,
//! step by step on two real desktops. Each step reopens its own workspace.
use super::*;
use crate::{
    calendar::{DAY, HOUR, MINUTE},
    replica::HpcPreset,
    workspace::Profile,
};
use chime_core::{
    reminders::{OccurrenceStatus, ReminderStatus},
    tasks::Progress,
};
use std::path::Path;
const START: i64 = 1_900_000_000_000;
const STEPS: [&str; 7] = [
    "host",
    "seed",
    "ubuntu-offline",
    "mac-offline",
    "ubuntu-merge",
    "mac-merge",
    "ubuntu-finish",
];
fn step(
    dir: &Path,
    name: &str,
    alias: &str,
    room: &str,
    relay: bool,
    mut sync: impl FnMut(&mut Desk) -> Result<Report, String>,
) -> Result<(), String> {
    let host = name == "host" || name.starts_with("ubuntu-");
    let profile = Profile::local(dir.join(room).join(if host { "ubuntu" } else { "mac" }));
    let mut d = profile.open(START)?;
    let mode = if relay {
        SyncConfig::relay(alias, room)
    } else if host {
        SyncConfig::host(room)
    } else {
        SyncConfig::ssh(alias, room)
    };
    if name != "host" && name != "seed" && d.data().sync != mode {
        return Err("unexpected destination".into());
    }
    match name {
        "host" => {
            assert!(d.data().tasks.todos.is_empty());
            d.configure(mode)?;
            d.save(START, |w, _| {
                w.preferences.show_pet = false;
                Ok(())
            })?;
            sync(&mut d)?;
        }
        "seed" => {
            assert!(d.data().tasks.todos.is_empty());
            let id = d.save(START, |w, s| {
                let id = w.tasks.create("paper", s)?;
                w.tasks.add_step(&id, "A", s)?;
                w.tasks.add_step(&id, "B", s)?;
                w.tasks.record(
                    &id,
                    None,
                    Progress {
                        position: "p.12".into(),
                        question: "式 4？".into(),
                        ..Default::default()
                    },
                    s,
                )?;
                w.tasks.create("to delete", s)?;
                Ok(id)
            })?;
            d.add_once("check", Some(&id), START + MINUTE, START)?;
            d.plan(|b| b.queue_hpc("GPU", START + 2 * DAY, START))?;
            d.configure(mode)?;
            assert!(sync(&mut d)?.sent > 0);
        }
        "mac-offline" | "ubuntu-offline" => {
            if host {
                assert!(sync(&mut d)?.received > 0);
            }
            let task = d
                .data()
                .tasks
                .todos
                .iter()
                .find(|t| t.title == "paper")
                .unwrap()
                .clone();
            let id = &task.id;
            let q = d.data().tasks.open_questions(id)[0].id.clone();
            let other = d
                .data()
                .tasks
                .todos
                .iter()
                .find(|t| t.title == "to delete")
                .unwrap()
                .id
                .clone();
            let gpu = d.data().reminders.reminders[1].id.clone();
            let time = START + DAY;
            d.save(time, |w, s| {
                w.tasks
                    .set_step_done(id, &task.steps[usize::from(host)].id, true, s)?;
                w.tasks.record(
                    id,
                    None,
                    Progress {
                        note: if host { "ubuntu" } else { "mac" }.into(),
                        ..Default::default()
                    },
                    s,
                )?;
                if host {
                    w.tasks.answer(id, &q, "附录 B", s)?;
                    w.tasks.edit(id, "paper", "equation", None, s)?;
                    w.hpc = HpcPreset {
                        days: 5,
                        hours: 1,
                        leads: vec![2 * HOUR],
                    };
                } else {
                    w.tasks.edit(id, "paper", "", Some(START + 3 * DAY), s)?;
                    w.tasks.edit(&other, "stale edit", "", None, s)?;
                }
                Ok(())
            })?;
            let fired = d.poll(time)?;
            assert_eq!(fired.len(), 1);
            let occurrence = &fired[0].id;
            if host {
                d.delete(&other, time)?;
                d.plan(|b| b.snooze(occurrence, time + 10 * MINUTE, time))?;
                d.plan(|b| b.allocate_hpc(Some(&gpu), "GPU", time, time + 5 * DAY, &[HOUR], time))?;
                // Simulate a closed laptop before the first post-edit exchange.
            } else {
                d.plan(|b| b.acknowledge(occurrence, time))?;
                sync(&mut d)?;
            }
        }
        "ubuntu-merge" | "mac-merge" | "ubuntu-finish" => {
            assert!(sync(&mut d)?.received > 0);
            let book = &d.data().tasks;
            let task = book.todos.iter().find(|t| !t.deleted).unwrap();
            assert_eq!(book.todos.iter().filter(|t| !t.deleted).count(), 1);
            assert_eq!(task.deadline_ms, Some(START + 3 * DAY));
            assert_eq!(task.notes, "equation");
            assert_eq!(task.steps.iter().filter(|s| s.is_done).count(), 2);
            assert_eq!(book.resume(&task.id).position, Some("p.12"));
            assert_eq!(book.for_task(&task.id).count(), 6);
            assert!(book.open_questions(&task.id).is_empty());
            assert_eq!(d.data().hpc.days, 5);
            assert_ne!(d.data().preferences.show_pet, host);
            let alarms = &d.data().reminders;
            assert!(alarms.unacknowledged().is_empty());
            assert!(alarms
                .occurrences
                .iter()
                .any(|o| o.title == "check" && o.status == OccurrenceStatus::Acknowledged));
            let gpu = alarms.reminders.iter().find(|r| r.title == "GPU").unwrap();
            let id = gpu.id.clone();
            match name {
                "ubuntu-merge" => {
                    assert_eq!(alarms.upcoming().len(), 1);
                    d.plan(|b| {
                        b.allocate_hpc(
                            Some(&id),
                            "GPU",
                            START + DAY,
                            START + 8 * DAY,
                            &[DAY, HOUR],
                            START + DAY,
                        )
                    })?;
                    sync(&mut d)?;
                }
                "mac-merge" => {
                    assert_eq!(alarms.upcoming().len(), 2);
                    d.plan(|b| b.release(&id, START + 2 * DAY))?;
                    sync(&mut d)?;
                }
                _ => {
                    assert!(alarms.upcoming().is_empty());
                    assert_eq!(gpu.status, ReminderStatus::Released);
                    let r = sync(&mut d)?;
                    assert_eq!((r.sent, r.received), (0, 0));
                    assert!(r.confirmed);
                }
            }
        }
        _ => return Err("unknown test step".into()),
    }
    Ok(())
}

#[test]
fn two_computers_work_offline_reopen_then_converge() -> Result<(), String> {
    let tmp = tempfile::tempdir().unwrap();
    for name in STEPS {
        step(tmp.path(), name, "my-ubuntu", "trial", false, |desk| {
            let role = if matches!(desk.data().sync, SyncConfig::Host { .. }) {
                Role::Host
            } else {
                Role::Guest
            };
            let mut relay = Room::new(tmp.path().to_owned(), role);
            let (batch, mut r) = exchange("trial", desk.device_id(), &desk.data().journal, |q| {
                relay.respond(q)
            })?;
            r.received = desk.receive(&batch)?;
            if r.received > 0 {
                exchange("trial", desk.device_id(), &desk.data().journal, |q| {
                    relay.respond(q)
                })?;
            }
            Ok(r)
        })?;
    }
    let open = |side: &str| {
        Profile::local(tmp.path().join("trial").join(side))
            .open(START)
            .unwrap()
    };
    let (a, b) = (open("mac"), open("ubuntu"));
    assert_ne!(a.device_id(), b.device_id());
    assert_eq!(a.data().tasks, b.data().tasks);
    assert_eq!(a.data().reminders, b.data().reminders);
    assert_eq!(a.data().journal, b.data().journal);
    Ok(())
}

#[test]
#[ignore = "Requires two explicitly selected machines and a fresh isolated group"]
fn real_desktop_step() -> Result<(), String> {
    let setting = |key: &str| std::env::var(key).map_err(|_| format!("missing {key}"));
    let root = setting("CHIME_TRIAL_ROOT")?;
    let room = setting("CHIME_TRIAL_GROUP")?;
    let name = setting("CHIME_TRIAL_STEP")?;
    let alias = setting("CHIME_TRIAL_ALIAS")?;
    validate_room(&room)?;
    assert!(STEPS.contains(&name.as_str()) && room.starts_with("trial-") && room.len() >= 12);
    assert!(Path::new(&root).is_absolute());
    let relay = std::env::var("CHIME_TRIAL_RELAY").is_ok_and(|s| s == "1");
    step(Path::new(&root), &name, &alias, &room, relay, once)
}
