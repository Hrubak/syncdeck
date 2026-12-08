//! Interval / daily scheduler. Mirrors src/lib/schedule.ts for the next-run display.
//!
//! Daily slots fire only if they fall while the app is running (no catch-up burst after
//! a restart). Interval jobs run when `last run + interval` has passed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveTime, TimeZone, Utc};

use crate::model::{Job, RunKind, RunStatus, Schedule, ScheduleKind};
use crate::runs::RunManager;
use crate::store::Store;

fn parse_hhmm(s: &str) -> NaiveTime {
    NaiveTime::parse_from_str(s, "%H:%M").unwrap_or(NaiveTime::from_hms_opt(0, 0, 0).unwrap())
}

/// First daily slot strictly after `from`.
pub fn next_daily(s: &Schedule, from: DateTime<Local>) -> Option<DateTime<Local>> {
    let t = parse_hhmm(&s.daily_time);
    for add in 0..8 {
        let day = from.date_naive() + chrono::Duration::days(add);
        let Some(dt) = Local.from_local_datetime(&day.and_time(t)).earliest() else { continue };
        if dt <= from {
            continue;
        }
        if !s.days.is_empty() && !s.days.contains(&dt.weekday().num_days_from_sunday()) {
            continue;
        }
        return Some(dt);
    }
    None
}

pub fn next_run(s: &Schedule, last_run: Option<DateTime<Utc>>, now: DateTime<Local>) -> Option<DateTime<Local>> {
    if !s.enabled {
        return None;
    }
    match s.kind {
        ScheduleKind::None => None,
        ScheduleKind::Interval => {
            let iv = chrono::Duration::minutes(s.interval_minutes.max(1) as i64);
            match last_run {
                None => Some(now + chrono::Duration::minutes(1)),
                Some(l) => {
                    let t = l.with_timezone(&Local) + iv;
                    Some(if t < now { now + chrono::Duration::minutes(1) } else { t })
                }
            }
        }
        ScheduleKind::Daily => next_daily(s, now),
    }
}

fn last_exec(store: &Store, job: &Job) -> Option<DateTime<Utc>> {
    let r = store.runs(Some(&job.id), Some(RunKind::Execute), 1).ok()?.into_iter().next()?;
    DateTime::parse_from_rfc3339(&r.started_at).ok().map(|d| d.with_timezone(&Utc))
}

pub fn decorate(store: &Store, mut job: Job) -> Job {
    let runs = store.runs(Some(&job.id), None, 50).unwrap_or_default();
    job.last_run = runs.iter().find(|r| r.kind == RunKind::Execute && r.status != RunStatus::Running).cloned().map(|mut r| {
        // dashboard cards don't need full resolution
        if r.speed_samples.len() > 120 {
            let step = r.speed_samples.len() / 120 + 1;
            r.speed_samples = r.speed_samples.into_iter().step_by(step).collect();
        }
        r
    });
    job.last_preview = runs.iter().find(|r| r.kind == RunKind::Preview && r.status != RunStatus::Running).cloned();
    let last = job.last_run.as_ref().and_then(|r| DateTime::parse_from_rfc3339(&r.started_at).ok()).map(|d| d.with_timezone(&Utc));
    job.next_run_at = next_run(&job.draft.schedule, last, Local::now()).map(|d| d.with_timezone(&Utc).to_rfc3339());
    job
}

/// `paused` (tray / Settings, in memory only): while set, nothing is started. Daily slots that
/// pass while paused are skipped, not caught up on resume.
pub fn spawn(store: Arc<Store>, runs: Arc<RunManager>, paused: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut last_tick = Local::now();
        loop {
            std::thread::sleep(Duration::from_secs(15));
            let now = Local::now();
            if paused.load(Ordering::Relaxed) {
                last_tick = now;
                continue;
            }
            let Ok(jobs) = store.jobs() else { continue };
            for job in jobs {
                let s = &job.draft.schedule;
                if !s.enabled || runs.is_job_running(&job.id) {
                    continue;
                }
                let due = match s.kind {
                    ScheduleKind::None => false,
                    ScheduleKind::Interval => {
                        let iv = chrono::Duration::minutes(s.interval_minutes.max(1) as i64);
                        match last_exec(&store, &job) {
                            Some(l) => l.with_timezone(&Local) + iv <= now,
                            None => true,
                        }
                    }
                    ScheduleKind::Daily => next_daily(s, last_tick).is_some_and(|slot| slot <= now),
                };
                if due {
                    log::info!("scheduler: starting {}", job.draft.name);
                    if let Err(e) = runs.start(job.clone(), RunKind::Execute) {
                        log::warn!("scheduler: {e}");
                    }
                }
            }
            last_tick = now;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sched(kind: ScheduleKind) -> Schedule {
        Schedule { kind, interval_minutes: 90, daily_time: "22:30".into(), days: vec![], enabled: true }
    }

    #[test]
    fn daily_next_is_today_or_tomorrow() {
        let s = sched(ScheduleKind::Daily);
        let morning = Local.with_ymd_and_hms(2026, 12, 7, 9, 0, 0).unwrap();
        assert_eq!(next_daily(&s, morning).unwrap(), Local.with_ymd_and_hms(2026, 12, 7, 22, 30, 0).unwrap());
        let late = Local.with_ymd_and_hms(2026, 12, 7, 23, 0, 0).unwrap();
        assert_eq!(next_daily(&s, late).unwrap(), Local.with_ymd_and_hms(2026, 12, 8, 22, 30, 0).unwrap());
    }

    #[test]
    fn daily_respects_weekdays() {
        let mut s = sched(ScheduleKind::Daily);
        s.days = vec![1]; // Monday
        let sat = Local.with_ymd_and_hms(2026, 12, 5, 9, 0, 0).unwrap(); // Saturday
        let n = next_daily(&s, sat).unwrap();
        assert_eq!(n.weekday(), chrono::Weekday::Mon);
    }

    #[test]
    fn interval_from_last_run() {
        let s = sched(ScheduleKind::Interval);
        let now = Local.with_ymd_and_hms(2026, 12, 7, 12, 0, 0).unwrap();
        let last = (now - chrono::Duration::minutes(30)).with_timezone(&Utc);
        assert_eq!(next_run(&s, Some(last), now).unwrap(), now + chrono::Duration::minutes(60));
        let overdue = (now - chrono::Duration::hours(5)).with_timezone(&Utc);
        assert_eq!(next_run(&s, Some(overdue), now).unwrap(), now + chrono::Duration::minutes(1));
    }

    #[test]
    fn disabled_has_no_next() {
        let mut s = sched(ScheduleKind::Daily);
        s.enabled = false;
        assert!(next_run(&s, None, Local::now()).is_none());
    }
}
