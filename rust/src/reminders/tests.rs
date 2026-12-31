use super::*;
use crate::{
    activity::{self, Command, Edit},
    store::{TaskFields, TaskPatch},
};
use chrono::{Duration, TimeZone};

struct Profile {
    _dir: tempfile::TempDir,
    tasks: Store,
    alerts: Connection,
    second: Connection,
    now: DateTime<Local>,
}
fn fixture() -> Result<Profile> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("demo.db");
    let now = Local
        .with_ymd_and_hms(2025, 6, 4, 10, 0, 0)
        .single()
        .unwrap();
    Ok(Profile {
        tasks: Store::open(&path)?,
        alerts: open(&path)?,
        second: open(&path)?,
        now,
        _dir: dir,
    })
}

fn add(store: &mut Store, due: &str, lead: Option<i32>) -> Result<i64> {
    let id = store
        .create_task(TaskFields {
            title: "测试 <会议>".into(),
            notes: "NEVER SEND THIS BODY".into(),
            due: Some(due.into()),
            reminder_minutes: lead,
            ..Default::default()
        })?
        .id;
    // The simulated scheduler starts in June 2025.
    store.0.execute("UPDATE tasks SET updated_at='2025-06-01T00:00:00Z',created_at='2025-06-01T00:00:00Z' WHERE id=?1",[id])?;
    Ok(id)
}

fn never(_: &str, _: &str) -> Result<()> {
    panic!("unexpected delivery")
}

#[test]
fn timely_once_per_deadline_and_cancelled_by_completion() -> Result<()> {
    let mut p = fixture()?;
    let due = "2025-06-04 10:15";
    let id = add(&mut p.tasks, due, None)?;
    add(&mut p.tasks, due, Some(-1))?;
    let complete = add(&mut p.tasks, due, Some(20))?;
    p.tasks.update_task(
        complete,
        TaskPatch {
            completed: Some(true),
            ..Default::default()
        },
    )?;
    tick(&mut p.alerts, p.now - Duration::seconds(1))?;
    assert!(inbox(&p.alerts, 10, 0)?.is_empty());
    tick(&mut p.alerts, p.now)?;
    tick(&mut p.second, p.now)?;
    let all = inbox(&p.alerts, 10, 0)?;
    assert_eq!(all.len(), 1);
    let mut delivered = false;
    deliver(
        &mut p.second,
        Channel::Desktop(true),
        p.now.timestamp(),
        |_, body| {
            assert!(!body.contains("会议") && !body.contains("NEVER"));
            delivered = true;
            Ok(())
        },
    )?;
    assert!(delivered);
    deliver(
        &mut p.alerts,
        Channel::Desktop(false),
        p.now.timestamp(),
        never,
    )?;
    mark(&p.alerts, all[0].id, 10, p.now.timestamp())?;
    tick(&mut p.second, p.now + Duration::minutes(9))?;
    assert!(inbox(&p.alerts, 10, 0)?[0].seen);
    tick(&mut p.second, p.now + Duration::minutes(10))?;
    assert!(!inbox(&p.alerts, 10, 0)?[0].seen);
    p.tasks.update_task(
        id,
        TaskPatch {
            completed: Some(true),
            ..Default::default()
        },
    )?;
    assert!(inbox(&p.alerts, 10, 0)?.is_empty());
    deliver(
        &mut p.alerts,
        Channel::Desktop(false),
        p.now.timestamp() + 600,
        never,
    )?;
    Ok(())
}

#[test]
fn paired_channel_consent_scoping_grouping_and_revocation() -> Result<()> {
    let mut p = fixture()?;
    let settings = Settings {
        wechat_session: Some("paired".into()),
        show_titles: true,
        ..Default::default()
    };
    settings.save(&mut p.alerts, &Settings::default())?;
    for _ in 0..3 {
        add(&mut p.tasks, "2025-06-04 10:09", None)?;
    }
    tick(&mut p.alerts, p.now)?;
    let now = p.now.timestamp();
    let channel = Channel::Wechat("paired", true);
    deliver(
        &mut p.second,
        Channel::Wechat("different", true),
        now,
        never,
    )?;
    let mut calls = 0;
    deliver(&mut p.second, channel, now, |title, text| {
        calls += 1;
        assert!(title.contains("3 条提醒"));
        assert!(text.contains("会议") && !text.contains("NEVER"));
        Ok(())
    })?;
    assert_eq!(calls, 1);
    deliver(&mut p.alerts, channel, now, never)?;
    add(&mut p.tasks, "2025-06-04 10:08", None)?;
    tick(&mut p.alerts, p.now)?;
    let foreground = Settings {
        background: false,
        ..settings.clone()
    };
    foreground.save(&mut p.alerts, &settings)?;
    deliver(&mut p.second, channel, now, never)?;
    deliver(&mut p.second, Channel::Desktop(true), now, never)?;
    let off = Settings {
        wechat_session: None,
        desktop: false,
        ..foreground.clone()
    };
    off.save(&mut p.alerts, &foreground)?;
    settings.save(&mut p.alerts, &off)?;
    deliver(&mut p.second, channel, now, never)?;
    deliver(&mut p.second, Channel::Desktop(false), now, never)?;
    Ok(())
}

#[test]
fn unknown_delivery_is_not_repeated_and_read_cancels_pending() -> Result<()> {
    let mut p = fixture()?;
    add(&mut p.tasks, "2025-06-04 10:02", None)?;
    tick(&mut p.alerts, p.now)?;
    let channel = Channel::Desktop(false);
    assert!(
        deliver(
            &mut p.alerts,
            channel,
            p.now.timestamp(),
            |_, _| anyhow::bail!("mock failure")
        )
        .is_err()
    );
    assert_eq!(inbox(&p.alerts, 5, 0)?[0].desktop, 3);
    deliver(&mut p.second, channel, p.now.timestamp(), never)?;
    add(&mut p.tasks, "2025-06-04 10:05", None)?;
    tick(&mut p.alerts, p.now)?;
    read_all(&p.alerts)?;
    deliver(&mut p.second, channel, p.now.timestamp(), never)?;
    Ok(())
}

#[test]
fn habit_checkins_dates_and_archive_cancel_reminders() -> Result<()> {
    let mut p = fixture()?;
    let day = p.now.date_naive();
    let id = activity::create(&mut p.alerts, "阅读", Some("10:00"))?;
    assert!(activity::create(&mut p.alerts, "坏时间", Some("25:00")).is_err());
    let archived = activity::create(&mut p.alerts, "跳绳", Some("10:00"))?;
    activity::update(
        &mut p.alerts,
        archived,
        Edit {
            archived: Some(true),
            ..Default::default()
        },
    )?;
    assert!(activity::checkin(&mut p.alerts, archived, day, true).is_err());
    assert!(activity::checkin(&mut p.alerts, id, day, true)?);
    assert!(!activity::checkin(&mut p.alerts, id, day, true)?);
    tick(&mut p.alerts, p.now)?;
    assert!(inbox(&p.second, 10, 0)?.is_empty());
    tick(&mut p.alerts, p.now + Duration::days(1))?;
    let n = inbox(&p.second, 10, 0)?;
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].item, id);
    activity::checkin(&mut p.alerts, id, day.succ_opt().unwrap(), true)?;
    assert!(inbox(&p.second, 10, 0)?.is_empty());
    Ok(())
}

#[test]
fn countdown_has_one_history_entry_and_one_alert_across_workers() -> Result<()> {
    let mut p = fixture()?;
    let started = activity::control(
        &mut p.alerts,
        Command::Start {
            title: "专注",
            minutes: 1,
        },
        None,
        p.now,
    )?
    .unwrap();
    let paused = activity::control(
        &mut p.second,
        Command::Pause,
        Some(started.version()),
        p.now + Duration::seconds(12),
    )?
    .unwrap();
    assert!(
        activity::control(
            &mut p.second,
            Command::Cancel,
            Some(started.version()),
            p.now
        )
        .is_err()
    );
    tick(&mut p.alerts, p.now + Duration::minutes(3))?;
    assert_eq!(activity::Timer::load(&p.alerts)?.unwrap(), paused);
    let at = p.now + Duration::minutes(4);
    activity::control(&mut p.second, Command::Resume, Some(paused.version()), at)?;
    tick(&mut p.alerts, at + Duration::seconds(47))?;
    assert!(inbox(&p.second, 10, 0)?.is_empty());
    tick(&mut p.alerts, at + Duration::seconds(48))?;
    tick(&mut p.second, at + Duration::seconds(55))?;
    assert!(activity::Timer::load(&p.alerts)?.is_none());
    let row: (usize, u32) =
        p.alerts
            .query_row("SELECT count(*),sum(seconds) FROM sessions", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
    assert_eq!(row, (1, 60));
    let items = inbox(&p.alerts, 20, 0)?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, "focus");
    Ok(())
}

#[test]
fn dates_midnight_timezone_and_renamed_profile_are_safe() -> Result<()> {
    let mut p = fixture()?;
    add(&mut p.tasks, "2025-06-04", None)?;
    add(&mut p.tasks, "2025-06-05 00:05", None)?;
    let id = add(&mut p.tasks, "2025-06-04 10:15", None)?;
    p.tasks.0.execute(
        "UPDATE tasks SET due=? WHERE id=?",
        params![(p.now + Duration::minutes(15)).to_rfc3339(), id],
    )?;
    tick(&mut p.alerts, p.now)?;
    assert_eq!(inbox(&p.alerts, 20, 0)?.len(), 1);
    let s = Settings {
        all_day_time: Some("10:00".into()),
        ..Default::default()
    };
    s.save(&mut p.alerts, &Settings::default())?;
    tick(&mut p.alerts, p.now)?;
    assert_eq!(inbox(&p.alerts, 20, 0)?.len(), 2);
    tick(
        &mut p.alerts,
        p.now + Duration::hours(14) - Duration::minutes(10),
    )?;
    assert_eq!(inbox(&p.alerts, 20, 0)?.len(), 3);
    assert!(
        Settings::default()
            .save(&mut p.alerts, &Settings::default())
            .is_err()
    );
    let other = p._dir.path().join("demo.sqlite");
    drop(Store::open(&other)?);
    let separate = open(&other)?;
    assert_eq!(Settings::load(&separate)?, Settings::default());
    assert!(inbox(&separate, 20, 0)?.is_empty());
    Ok(())
}

#[test]
fn edited_deadline_supersedes_snooze_and_peer_confirmation() -> Result<()> {
    let mut p = fixture()?;
    let id = add(&mut p.tasks, "2025-06-04 10:05", None)?;
    tick(&mut p.alerts, p.now)?;
    let notification = inbox(&p.alerts, 20, 0)?[0].id;
    mark(&p.alerts, notification, 10, p.now.timestamp())?;
    p.tasks.update_task(
        id,
        TaskPatch {
            due: Some(Some("2025-06-04 11:05".into())),
            ..Default::default()
        },
    )?;
    // Store edits use the wall clock. Set the edit time to this simulation's clock.
    p.tasks.0.execute(
        "UPDATE tasks SET updated_at=?1 WHERE id=?2",
        params![p.now.to_rfc3339(), id],
    )?;
    tick(&mut p.second, p.now + Duration::minutes(11))?;
    assert!(inbox(&p.second, 20, 0)?.is_empty());
    tick(&mut p.second, p.now + Duration::minutes(50))?;
    assert_eq!(inbox(&p.second, 20, 0)?.len(), 1);
    assert!(mark(&p.alerts, notification, 0, p.now.timestamp()).is_err());
    let stale = activity::create(&mut p.alerts, "阅读", None)?;
    let before = activity::habit(&p.alerts, stale)?;
    activity::update(
        &mut p.alerts,
        stale,
        Edit {
            name: Some("运动"),
            ..Default::default()
        },
    )?;
    assert!(
        activity::update(
            &mut p.second,
            stale,
            Edit {
                expected_revision: Some(before.revision),
                name: Some("清理"),
                ..Default::default()
            }
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn pairing_revocation_does_not_reset_new_owner_and_preview_tracks_snooze() -> Result<()> {
    let mut p = fixture()?;
    let current = Settings {
        wechat_session: Some("recent".into()),
        ..Default::default()
    };
    current.save(&mut p.alerts, &Settings::default())?;
    clear_pairing(&mut p.second, "old")?;
    assert_eq!(Settings::load(&p.alerts)?, current);
    add(&mut p.tasks, "2025-06-04 10:12", None)?;
    tick(&mut p.alerts, p.now)?;
    let n = inbox(&p.alerts, 1, 0)?[0].id;
    mark(&p.alerts, n, 10, p.now.timestamp())?;
    activity::control(
        &mut p.alerts,
        Command::Start {
            title: "设计",
            minutes: 25,
        },
        None,
        p.now,
    )?;
    let events = preview(&p.second, &current, p.now, 1)?;
    assert_eq!(events.len(), 3);
    assert_eq!(
        events[0].scheduled,
        (p.now + Duration::minutes(10)).naive_local()
    );
    assert_eq!(
        events[1].scheduled,
        (p.now + Duration::minutes(12)).naive_local()
    );
    assert_eq!(events[2].kind, "focus");
    clear_pairing(&mut p.second, "recent")?;
    assert!(Settings::load(&p.alerts)?.wechat_session.is_none());
    Ok(())
}

#[test]
fn created_forty_seconds_before_deadline_waits_then_fires_once() -> Result<()> {
    let mut p = fixture()?;
    let created = p.now + Duration::seconds(20);
    let id = add(&mut p.tasks, "2025-06-04 10:01", None)?;
    p.tasks.0.execute(
        "UPDATE tasks SET created_at=?1,updated_at=?1 WHERE id=?2",
        params![created.to_rfc3339(), id],
    )?;
    let due = p.now + Duration::minutes(1);
    for time in [created, due - Duration::seconds(1)] {
        tick(&mut p.alerts, time)?;
        assert!(inbox(&p.alerts, 5, 0)?.is_empty());
        let next = preview(&p.alerts, &Settings::default(), time, 1)?;
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].scheduled, due.naive_local());
    }
    tick(&mut p.second, due)?;
    let channel = Channel::Desktop(true);
    let mut count = 0;
    deliver(&mut p.alerts, channel, due.timestamp(), |title, _| {
        assert!(title.contains("到期"));
        count += 1;
        Ok(())
    })?;
    assert_eq!(count, 1);
    tick(&mut p.alerts, due + Duration::seconds(15))?;
    deliver(&mut p.second, channel, due.timestamp() + 15, never)?;
    assert!(preview(&p.alerts, &Settings::default(), due, 1)?.is_empty());
    Ok(())
}

#[test]
fn unread_or_read_advance_does_not_consume_deadline_or_repeat_snooze() -> Result<()> {
    for snooze in [None, Some(0), Some(10)] {
        let mut p = fixture()?;
        add(&mut p.tasks, "2025-06-04 10:10", None)?;
        let channel = Channel::Desktop(false);
        let mut titles = vec![];
        for mins in [-5, 0, 9, 10, 11] {
            let at = p.now + Duration::minutes(mins);
            tick(&mut p.alerts, at)?;
            tick(&mut p.second, at)?;
            deliver(&mut p.alerts, channel, at.timestamp(), |title, _| {
                titles.push(title.to_owned());
                Ok(())
            })?;
            deliver(&mut p.second, channel, at.timestamp(), never)?;
            if mins == 0
                && let Some(delay) = snooze
            {
                let first = inbox(&p.alerts, 10, 0)?;
                assert!(first[0].advance);
                mark(&p.second, first[0].id, delay, at.timestamp())?;
            }
        }
        assert_eq!(titles.len(), 2);
        assert!(titles[0].contains("提前") && titles[1].contains("到期"));
        let current = inbox(&p.alerts, 10, 0)?;
        assert_eq!(current.len(), 1);
        assert!(!current[0].seen && !current[0].advance);
    }
    Ok(())
}

#[test]
fn waking_after_due_skips_the_advance_and_completion_suppresses_follow_up() -> Result<()> {
    let mut p = fixture()?;
    let id = add(&mut p.tasks, "2025-06-04 10:15", None)?;
    let zero = add(&mut p.tasks, "2025-06-04 10:15", Some(0))?;
    tick(&mut p.alerts, p.now)?;
    assert_eq!(inbox(&p.alerts, 10, 0)?.len(), 1);
    p.tasks.update_task(
        id,
        TaskPatch {
            completed: Some(true),
            ..Default::default()
        },
    )?;
    let other = add(&mut p.tasks, "2025-06-04 10:17", None)?;
    tick(&mut p.alerts, p.now + Duration::minutes(18))?;
    let items = inbox(&p.second, 10, 0)?;
    assert_eq!(items.len(), 2);
    assert!(
        items
            .iter()
            .all(|n| !n.advance && [zero, other].contains(&n.item))
    );
    Ok(())
}

#[test]
fn stale_advance_is_not_delivered_on_wake_and_old_date_fields_do_not_block_others() -> Result<()> {
    let mut p = fixture()?;
    let settings = Settings {
        wechat_session: Some("fixture".into()),
        ..Default::default()
    };
    settings.save(&mut p.alerts, &Settings::default())?;
    for created in ["2025-06-03", "unparseable"] {
        let id = add(&mut p.tasks, "2025-06-04 10:15", None)?;
        p.tasks.0.execute(
            "UPDATE tasks SET created_at=?1 WHERE id=?2",
            params![created, id],
        )?;
    }
    tick(&mut p.alerts, p.now)?;
    assert_eq!(inbox(&p.alerts, 10, 0)?.len(), 1);
    let deadline = p.now + Duration::minutes(15);
    let wx = Channel::Wechat("fixture", false);
    deliver(&mut p.second, wx, deadline.timestamp(), never)?;
    tick(&mut p.alerts, deadline)?;
    let items = inbox(&p.alerts, 10, 0)?;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|n| !n.advance));
    let mut sent = false;
    deliver(&mut p.second, wx, deadline.timestamp(), |_, _| {
        sent = true;
        Ok(())
    })?;
    assert!(sent);
    deliver(&mut p.alerts, wx, deadline.timestamp(), never)?;
    Ok(())
}

#[test]
fn already_delivered_old_short_notice_is_not_replayed_on_upgrade() -> Result<()> {
    let mut p = fixture()?;
    let id = add(&mut p.tasks, "2025-06-04 10:01", None)?;
    let created = (p.now + Duration::seconds(20)).to_rfc3339();
    p.tasks.0.execute(
        "UPDATE tasks SET created_at=?1 WHERE id=?2",
        params![created, id],
    )?;
    p.alerts.execute("INSERT INTO notifications(kind,item,identity,due,fired,desktop,wx) VALUES ('task',?1,?2,'2025-06-04T10:01:00',?3,2,1)",params![id,created,p.now.timestamp()+20])?;
    tick(&mut p.alerts, p.now + Duration::minutes(6))?;
    deliver(
        &mut p.alerts,
        Channel::Desktop(false),
        p.now.timestamp() + 360,
        never,
    )?;
    assert_eq!(inbox(&p.alerts, 5, 0)?[0].desktop, 2);
    Ok(())
}

#[test]
fn longer_lead_after_delivered_advance_keeps_the_deadline() -> Result<()> {
    let mut p = fixture()?;
    let id = add(&mut p.tasks, "2025-06-04 10:15", None)?;
    let created = (p.now - Duration::minutes(15)).to_rfc3339();
    p.tasks.0.execute(
        "UPDATE tasks SET created_at=?1 WHERE id=?2",
        params![created, id],
    )?;
    tick(&mut p.alerts, p.now)?;
    deliver(
        &mut p.alerts,
        Channel::Desktop(true),
        p.now.timestamp(),
        |_, _| Ok(()),
    )?;
    let advance = inbox(&p.alerts, 1, 0)?.remove(0);
    assert!(advance.advance && advance.desktop == 2);
    let before = Settings::load(&p.alerts)?;
    Settings {
        lead_minutes: 60,
        ..before.clone()
    }
    .save(&mut p.alerts, &before)?;
    let later = p.now + Duration::minutes(5);
    let next = preview(&p.alerts, &Settings::load(&p.alerts)?, later, 1)?;
    assert_eq!(next.len(), 1);
    assert!(!next[0].advance);
    let at = p.now + Duration::minutes(15) + Duration::seconds(2);
    tick(&mut p.alerts, at)?;
    tick(&mut p.second, at)?;
    let notices = inbox(&p.alerts, 10, 0)?;
    assert_eq!(notices.len(), 1);
    assert!(!notices[0].advance);
    assert_ne!(advance.id, notices[0].id);
    assert_eq!(notices[0].desktop, 1);
    Ok(())
}
