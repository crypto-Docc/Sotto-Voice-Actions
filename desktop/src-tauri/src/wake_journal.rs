//! Process-local event types only. Never store a phrase, even on a match.

use crate::mutex_recover::lock;
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager};

const LIMIT: usize = 50;

#[derive(Clone, Serialize)]
struct Entry {
    id: u64,
    at: u64,
    kind: &'static str,
    word: Option<()>,
}

#[derive(Clone, Default, Serialize)]
pub(crate) struct Snapshot {
    revision: u64,
    entries: VecDeque<Entry>,
    #[serde(skip)]
    retention: crate::history::RetentionPolicy,
}

impl Snapshot {
    fn expire(&mut self, now: u64) {
        let age = self.retention.max_age_seconds.max(0) as u64 * 1000;
        let count = self.retention.max_entries;
        let size = self.entries.len();
        self.entries
            .retain(|entry| age == 0 || now.saturating_sub(entry.at) < age);
        if count > 0 {
            self.entries.truncate(count as usize);
        }
        if self.entries.len() < size {
            self.revision += 1;
        }
    }
    fn push(&mut self, at: u64, kind: &'static str, _word: Option<&str>) {
        self.expire(at);
        // Continuous background audio can produce a clip every 1.3 s. Keep the
        // first indication of each result and don't drown out real activations.
        if matches!(kind, "clip" | "miss" | "empty" | "busy" | "mic_uncertain")
            && self
                .entries
                .iter()
                .take_while(|e| {
                    matches!(e.kind, "clip" | "miss" | "empty" | "busy" | "mic_uncertain")
                })
                .any(|e| e.kind == kind && at.saturating_sub(e.at) < 15_000)
        {
            return;
        }
        if self.entries.len() == LIMIT {
            self.entries.pop_back();
        }
        self.revision += 1;
        self.entries.push_front(Entry {
            id: self.revision,
            at,
            kind,
            word: None,
        });
        self.expire(at);
    }

    fn clear(&mut self) {
        // A delayed pre-clear notification must never outrank the empty snapshot.
        self.revision += 1;
        self.entries.clear();
    }
}

#[derive(Default)]
struct Journal(Mutex<Snapshot>);

pub(crate) fn install(app: &AppHandle) {
    app.manage(Journal::default());
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// Daily buckets contain no timestamps. Expire a whole local day as soon
// as its oldest possible event reaches the deadline.
fn prune_activity(db: &rusqlite::Connection, seconds: i64) -> rusqlite::Result<()> {
    if seconds <= 0 {
        return Ok(());
    }
    let offset = format!("-{seconds} seconds");
    let tx = db.unchecked_transaction()?;
    for sql in [
        "DELETE FROM stats_daily WHERE date <= date('now', ?1, 'localtime')",
        "DELETE FROM llm_fallback_reasons WHERE date <= date('now', ?1, 'localtime')",
    ] {
        tx.execute(sql, [&offset])?;
    }
    tx.execute(
        "DELETE FROM telemetry_outbox WHERE created_at <= unixepoch('now') - ?1",
        [seconds],
    )?;
    tx.commit()
}

pub(crate) fn apply_retention(app: &AppHandle, policy: crate::history::RetentionPolicy) {
    crate::structured_log::apply_retention(policy);
    crate::recordings::expire_saved(policy);
    if let Some(state) = app.try_state::<crate::state::AppState>() {
        if let Err(err) = prune_activity(&lock(&state.db), policy.max_age_seconds) {
            log::warn!("activity cleanup will retry: {err}");
        }
    }
    let _ = change(app, |s| {
        s.retention = policy;
        s.expire(now_ms());
    });
}

pub(crate) fn start_maintenance(app: &AppHandle) {
    let Ok(path) = crate::config::config_path(app) else {
        return;
    };
    let refresh = |app: &AppHandle| {
        let _ = crate::config::read_locked(&path, |cfg| {
            apply_retention(
                app,
                crate::history::RetentionPolicy::from_config(cfg.as_value()),
            )
        });
    };
    refresh(app);
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("sotto-retention".into())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            let _ = crate::config::read_locked(&path, |cfg| {
                apply_retention(
                    &app,
                    crate::history::RetentionPolicy::from_config(cfg.as_value()),
                )
            });
            let state = app.state::<crate::state::AppState>();
            crate::history::prune_to_settings(&app, &state.db);
        });
}

fn change(app: &AppHandle, update: impl FnOnce(&mut Snapshot)) -> Result<Snapshot, String> {
    let journal = app.try_state::<Journal>().ok_or("unsupported")?;
    let snapshot = {
        let mut current = lock(&journal.0);
        let before = current.revision;
        update(&mut current);
        if before == current.revision {
            return Ok(current.clone());
        }
        current.clone()
    };
    let _ = app.emit_to("main", "wake-journal", &snapshot);
    Ok(snapshot)
}

pub(crate) fn record(app: &AppHandle, kind: &'static str, word: Option<&str>) {
    let _ = change(app, |current| {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        current.push(at, kind, word);
    });
}

#[tauri::command]
pub(crate) fn wake_journal(app: AppHandle) -> Result<Snapshot, String> {
    change(&app, |s| s.expire(now_ms()))
}

#[tauri::command]
pub(crate) fn clear_wake_journal(app: AppHandle) -> Result<Snapshot, String> {
    change(&app, Snapshot::clear)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_deadline_prunes_daily_metrics_and_pending_events() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("
            CREATE TABLE stats_daily (date TEXT);
            CREATE TABLE llm_fallback_reasons (date TEXT);
            CREATE TABLE telemetry_outbox (created_at INTEGER);
            INSERT INTO stats_daily VALUES (date('now','-7 days','localtime')), (date('now','localtime'));
            INSERT INTO llm_fallback_reasons SELECT date FROM stats_daily;
            INSERT INTO telemetry_outbox VALUES (unixepoch()-604800), (unixepoch());
        ").unwrap();
        for (age, remaining) in [(0, 2), (604800, 1), (604800, 1)] {
            prune_activity(&db, age).unwrap();
            for table in ["stats_daily", "llm_fallback_reasons", "telemetry_outbox"] {
                let count: i64 = db
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                assert_eq!(count, remaining);
            }
        }
    }

    #[test]
    fn background_does_not_evict_the_last_command_immediately() {
        let mut s = Snapshot::default();
        s.push(0, "matched", Some("Jarvis"));
        for i in 0..100 {
            s.push(i * 1300, "clip", None);
            s.push(i * 1300 + 100, "miss", None);
        }
        assert!(s.entries.len() < 25);
        assert_eq!(s.entries.back().unwrap().kind, "matched");
        s.push(131000, "matched", Some("Jarvis"));
        assert_eq!(s.entries.front().unwrap().kind, "matched");
    }

    #[test]
    fn keeps_the_last_fifty_in_insertion_order_even_when_timestamps_tie() {
        let mut snapshot = Snapshot::default();
        for _ in 0..53 {
            snapshot.push(123, "checking", None);
        }
        assert_eq!(snapshot.revision, 53);
        let ids: Vec<_> = snapshot.entries.iter().map(|e| e.id).collect();
        assert_eq!(ids, (4..=53).rev().collect::<Vec<u64>>());
    }

    #[test]
    fn even_matches_omit_words() {
        let mut snapshot = Snapshot::default();
        snapshot.push(100, "matched", Some("Jarvis"));
        snapshot.push(101, "error", Some("discard me"));
        assert_eq!(
            serde_json::to_value(snapshot).unwrap(),
            serde_json::json!({
                "revision": 2,
                "entries": [
                    {"id": 2, "at": 101, "kind": "error", "word": null},
                    {"id": 1, "at": 100, "kind": "matched", "word": null}
                ]
            })
        );
    }

    #[test]
    fn applies_both_global_limits_at_the_boundary() {
        let mut s = Snapshot::default();
        s.retention.max_age_seconds = 604800;
        s.retention.max_entries = 2;
        for at in [1, 2, 3] {
            s.push(at, "matched", None);
        }
        assert_eq!(s.entries.len(), 2);
        s.expire(604800002);
        assert_eq!(s.entries.len(), 1);
        s.expire(604800003);
        assert!(s.entries.is_empty());
        s.retention.max_age_seconds = 0;
        s.retention.max_entries = 0;
        s.push(0, "matched", None);
        s.expire(u64::MAX);
        assert_eq!(s.entries.len(), 1);
    }
    #[test]
    fn clearing_invalidates_old_snapshots_and_never_reuses_ids() {
        let mut snapshot = Snapshot::default();
        snapshot.push(1, "matched", Some("Jarvis"));
        let old = snapshot.clone();
        snapshot.clear();
        assert!(snapshot.entries.is_empty());
        assert!(snapshot.revision > old.revision);
        snapshot.clear();
        snapshot.push(2, "matched", None);
        assert_eq!(snapshot.entries.len(), 1);
        assert_eq!(snapshot.entries[0].id, 4);
        assert!(snapshot.entries[0].word.is_none());
    }
}
