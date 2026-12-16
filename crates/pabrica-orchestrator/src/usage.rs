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
