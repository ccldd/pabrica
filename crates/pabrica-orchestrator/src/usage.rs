//! Claude usage per turn (decision U3): recorded from the driver's sink, summed for Settings.

use pabrica_agents::TurnUsage;
use pabrica_core::*;

use crate::chat::Chats;
use crate::persist::{Change, EngineStore};
use crate::state::State;

/// Stores one record per model of a finished turn, labelled with its task, row and operation.
pub fn record(state: &mut State, chats: &Chats, u: TurnUsage, now: Timestamp) {
    let mut base = UsageRecord {
        at: now,
        session: Some(u.session.clone()),
        chat: None,
        task: None,
        row: None,
        agent: None,
        operation: String::new(),
        model: String::new(),
        tokens: UsageTokens::default(),
        cost_usd: 0.0,
    };
    if let Some(s) = state.session(&u.session) {
        base.agent = Some(s.agent_id.clone());
        base.task = s.task_id.clone();
        if let Some(t) = s.task_id.as_ref().and_then(|t| state.task(t).ok()) {
            base.row = Some(t.row_id.clone());
            base.operation = operation_of(t.kind);
        }
    } else if let Some(chat) = chats.by_session(&u.session) {
        base.chat = Some(chat);
        base.operation = CHAT_OPERATION.into();
    } else {
        return;
    }
    for m in u.models {
        state.out.changes.push(Change::Usage(UsageRecord {
            model: m.model,
            tokens: m.tokens,
            cost_usd: m.cost_usd,
            ..base.clone()
        }));
    }
    state.out.events.push(Event::changed(Topic::Usage, vec![]));
}

/// `usage.summary`: the stored records in `range`, with row titles for labels.
pub async fn summary(
    store: &std::sync::Arc<dyn EngineStore>,
    state: &State,
    range: UsageRange,
    now: Timestamp,
) -> Result<Reply, EngineError> {
    let offset = *chrono::Local::now().offset();
    let records = store
        .usage(range.start(now, offset))
        .await
        .map_err(|e| EngineError::new(ErrorCode::Internal, e.to_string()))?;
    let mut s = summarize_usage(&records, range, now, offset);
    for g in &mut s.by_row {
        if let Ok(r) = state.row(&RowId(g.key.clone())) {
            g.label = r.title.clone();
        }
    }
    Ok(Reply::Usage(Box::new(s)))
}

/// Usage totals per Claude session in the store's kv, so a resume after a restart counts only new usage.
#[derive(Debug)]
pub struct StoreBaselines(pub pabrica_store::Store);

impl StoreBaselines {
    fn key(claude_session: &str) -> String {
        format!("usage.baseline.{claude_session}")
    }
}

// The driver calls these from its async stream reader, so SQLite runs off the async workers.
impl pabrica_agents::stream::UsageBaselines for StoreBaselines {
    fn get(&self, claude_session: &str) -> Option<Vec<ModelUsage>> {
        let read = || {
            self.0
                .kv_get(&Self::key(claude_session))
                .inspect_err(|e| tracing::warn!("reading a usage baseline: {e}"))
                .ok()
                .flatten()
        };
        match tokio::runtime::Handle::try_current() {
            Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(read)
            }
            _ => read(),
        }
    }

    fn put(&self, claude_session: &str, totals: &[ModelUsage]) {
        let (store, key, totals) = (self.0.clone(), Self::key(claude_session), totals.to_vec());
        let save = move || {
            if let Err(e) = store.kv_set(&key, &totals) {
                tracing::warn!("saving a usage baseline: {e}");
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(h) => drop(h.spawn_blocking(save)),
            Err(_) => save(),
        }
    }
}

#[cfg(test)]
mod baseline_tests {
    use pabrica_agents::stream::{StreamState, TurnResult, UsageBaselines};
    use std::sync::Arc;

    use super::*;

    fn result(session: &str, output: u64, cost: f64) -> TurnResult {
        TurnResult {
            session_id: Some(session.into()),
            model_usage: vec![ModelUsage {
                model: "claude-opus-5-5".into(),
                tokens: UsageTokens {
                    output,
                    ..Default::default()
                },
                cost_usd: cost,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_resume_after_a_restart_counts_only_new_usage() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("pabrica.db");
        let open = || -> Arc<dyn UsageBaselines> {
            Arc::new(StoreBaselines(pabrica_store::Store::open(&db).unwrap()))
        };
        let mut first = StreamState::with_baselines(Some(open()));
        assert_eq!(
            first.turn_usage(&result("s-1", 80, 1.0))[0].tokens.output,
            80
        );
        first.exited_cleanly();
        // A new store on the same file stands for a restarted app; the resumed process reports its totals.
        let turn = StreamState::with_baselines(Some(open())).turn_usage(&result("s-1", 95, 1.25));
        assert_eq!(turn[0].tokens.output, 15);
        assert!((turn[0].cost_usd - 0.25).abs() < 1e-9);
        // Another Claude session starts from nothing.
        let other = StreamState::with_baselines(Some(open())).turn_usage(&result("s-2", 10, 0.1));
        assert_eq!(other[0].tokens.output, 10);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn baselines_are_read_and_saved_off_the_async_workers() {
        let dir = tempfile::tempdir().unwrap();
        let b = StoreBaselines(pabrica_store::Store::open(&dir.path().join("p.db")).unwrap());
        let totals = result("s-1", 5, 0.5).model_usage;
        b.put("s-1", &totals);
        for _ in 0..200 {
            if b.get("s-1").is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(b.get("s-1"), Some(totals));
    }
}
