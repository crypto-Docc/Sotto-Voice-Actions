//! Consent metadata travels alongside a single settings write, never in config.
use super::{Telemetry, TelemetryEvent};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    FirstDictation,
    Settings,
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Interface(&'static str);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TelemetryDecision {
    source: Source,
    #[serde(deserialize_with = "interface")]
    ui_language: Interface,
}

fn interface<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Interface, D::Error> {
    let code = String::deserialize(input)?;
    crate::ui_text::LOCALES
        .iter()
        .copied()
        .find(|&tag| tag == code)
        .map(Interface)
        .ok_or_else(|| serde::de::Error::custom("unsupported interface language"))
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct DecisionPayload {
    source: Source,
    ui_language: Interface,
    transcription_count_bucket: &'static str,
    days_since_first_use_bucket: &'static str,
}

#[derive(Debug, PartialEq)]
enum Action {
    Keep,
    Enable,
}

impl TelemetryDecision {
    fn action(&self, previous: Option<bool>, enabled: bool) -> Option<Action> {
        match (previous, enabled) {
            (None, true) => Some(Action::Keep),
            (Some(false), true) => Some(Action::Enable),
            _ => None,
        }
    }

    fn payload(&self, db: &Connection) -> rusqlite::Result<DecisionPayload> {
        // Daily rows expire after a year. A larger lifetime total means the
        // first dictation predates the retained window.
        let (count, retained, days): (i64, i64, Option<i64>) = db.query_row(
            "SELECT COALESCE((SELECT CAST(value AS INTEGER) FROM stats_totals
                      WHERE key = 'total_transcriptions'), 0),
                    COALESCE(SUM(count), 0),
                    CAST(julianday('now','localtime','start of day') - julianday(MIN(date)) AS INTEGER)
             FROM stats_daily WHERE count > 0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(DecisionPayload {
            source: self.source,
            ui_language: self.ui_language,
            transcription_count_bucket: match count.max(retained) {
                0 => "0",
                1 => "1",
                2..=5 => "2-5",
                6..=20 => "6-20",
                _ => "21+",
            },
            days_since_first_use_bucket: match days {
                _ if count > retained => "31+",
                Some(0) => "0",
                Some(1..=7) => "1-7",
                Some(8..=30) => "8-30",
                Some(31..) => "31+",
                _ => "unknown",
            },
        })
    }
}

impl Telemetry {
    /// Called by the serialized config writer after the gate has changed.
    pub(crate) fn record_decision(
        &self,
        decision: TelemetryDecision,
        previous: Option<bool>,
        enabled: bool,
        db: &Arc<Mutex<Connection>>,
    ) {
        let Some(action) = decision.action(previous, enabled) else {
            return;
        };
        if !self.is_configured() || self.is_enabled() != enabled {
            return;
        }
        let Ok(conn) = db.try_lock() else { return };
        let Ok(payload) = decision.payload(&conn) else {
            return;
        };
        self.enqueue(match action {
            Action::Keep => TelemetryEvent::KeptEnabled(payload),
            Action::Enable => TelemetryEvent::Enabled(payload),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions_only_accept_installed_interface_codes() {
        for &tag in crate::ui_text::LOCALES {
            let decision: TelemetryDecision = serde_json::from_value(serde_json::json!({
                "source": "settings", "ui_language": tag
            }))
            .unwrap();
            assert_eq!(decision.ui_language.0, tag);
        }
        assert!(serde_json::from_str::<TelemetryDecision>(
            r#"{"source":"settings","ui_language":"en-US-private"}"#
        )
        .is_err());
    }

    #[test]
    fn only_explicit_opt_in_can_report_a_decision() {
        let decision: TelemetryDecision =
            serde_json::from_str(r#"{"source":"settings","ui_language":"en"}"#).unwrap();
        assert_eq!(decision.action(None, true), Some(Action::Keep));
        assert_eq!(decision.action(Some(false), true), Some(Action::Enable));
        assert_eq!(decision.action(None, false), None);
        assert_eq!(decision.action(Some(true), false), None);
        assert_eq!(decision.action(Some(false), false), None);
        assert_eq!(decision.action(Some(true), true), None);
        assert!(serde_json::from_str::<TelemetryDecision>(
            r#"{"source":"secret","ui_language":"en"}"#
        )
        .is_err());
    }

    #[test]
    fn opt_in_payload_uses_only_buckets() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE stats_totals(key TEXT, value REAL);
            CREATE TABLE stats_daily(date TEXT, count INTEGER);
            INSERT INTO stats_daily VALUES (date('now','localtime','-8 days'), 6);",
        )
        .unwrap();
        let decision = TelemetryDecision {
            source: Source::FirstDictation,
            ui_language: Interface("ru"),
        };
        let payload = serde_json::to_value(decision.payload(&conn).unwrap()).unwrap();
        assert_eq!(payload["source"], "first_dictation");
        assert_eq!(payload["transcription_count_bucket"], "6-20");
        assert_eq!(payload["days_since_first_use_bucket"], "8-30");
        assert_eq!(payload.as_object().unwrap().len(), 4);
    }
}
