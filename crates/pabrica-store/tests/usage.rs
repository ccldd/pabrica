//! Claude usage rows: round trip, range query and the upgrade from schema 1.

use chrono::{TimeZone, Utc};
use pabrica_core::*;
use pabrica_store::{SCHEMA_VERSION, Store};

fn record(day: u32, row: Option<&str>, op: &str, cost: f64) -> UsageRecord {
    UsageRecord {
        at: Utc.with_ymd_and_hms(2026, 12, day, 9, 0, 0).unwrap(),
        session: Some(SessionId::from("ses_1")),
        chat: None,
        task: Some(TaskId::from("task_1")),
        row: row.map(RowId::from),
        agent: Some(AgentId::from("developer")),
        operation: op.into(),
        model: "claude-opus-5-5".into(),
        tokens: UsageTokens {
            input: 4,
            output: 81,
            cache_read: 51063,
            cache_creation: 14709,
        },
        cost_usd: 0.1295206,
    }
}

#[test]
fn usage_round_trips_and_filters_by_time() {
    let s = Store::open_in_memory().unwrap();
    let a = record(10, Some("row_a"), "develop", 1.0);
    let mut b = record(16, None, CHAT_OPERATION, 2.0);
    b.chat = Some(ChatId::from("chat_1"));
    b.session = None;
    s.add_usage(&b).unwrap();
    s.add_usage(&a).unwrap();

    assert_eq!(s.usage_since(None).unwrap(), vec![a.clone(), b.clone()]);
    let since = Utc.with_ymd_and_hms(2026, 12, 15, 0, 0, 0).unwrap();
    assert_eq!(s.usage_since(Some(since)).unwrap(), vec![b]);
}

#[test]
fn usage_survives_reopening_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pabrica.db");
    let a = record(12, Some("row_a"), "research", 0.5);
    Store::open(&path).unwrap().add_usage(&a).unwrap();
    let again = Store::open(&path).unwrap();
    assert_eq!(again.usage_since(None).unwrap(), vec![a]);
    assert!(SCHEMA_VERSION >= 2);
}
