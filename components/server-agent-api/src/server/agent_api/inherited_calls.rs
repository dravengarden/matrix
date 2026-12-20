//! A session that took over another one's work may read the results of the
//! calls that session started: its relayed completion notices point there.
//! Reading only; a new round, cancel or approval stays with the call's parent.
use super::super::AppState;
use crate::core::SessionMeta;
use crate::managed_calls::service::Ledger;
use std::collections::HashSet;

/// The ledger of the replaced same-owner session that started `call_id`, or
/// `None` when this session's own ledger answers.
pub(super) async fn ledger(
    state: &AppState,
    meta: &SessionMeta,
    own: &Ledger,
    call_id: &str,
) -> Result<Option<Ledger>, String> {
    let Some(store) = state.store.as_ref() else {
        return Ok(None);
    };
    if meta.continued_from.is_none() || started(own, call_id).await? {
        return Ok(None);
    }
    let mut seen = HashSet::from([meta.id.clone()]);
    let mut next = meta.continued_from.clone();
    while let Some(id) = next.filter(|id| seen.insert(id.clone())) {
        let Some(source) = state.hub.session_info(&id).map(|info| info.meta) else {
            break;
        };
        if source.owner_user_id != meta.owner_user_id {
            break;
        }
        if let Ok(ledger) = Ledger::for_parent(store.clone(), &state.service_id, &source)
            && started(&ledger, call_id).await?
        {
            return Ok(Some(ledger));
        }
        next = source.continued_from;
    }
    Ok(None)
}

async fn started(ledger: &Ledger, call_id: &str) -> Result<bool, String> {
    ledger
        .inspect(call_id)
        .await
        .map(|record| record.is_some())
        .map_err(|error| {
            tracing::warn!(call_id, %error, "inherited call lookup failed");
            "unavailable".to_owned()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_calls::{Request, service::Choice};
    use crate::server::capability_exposure::test_support::Fixture;

    #[tokio::test]
    async fn a_continuation_reads_calls_of_the_sessions_it_replaced() {
        let fixture = Fixture::new(std::sync::Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let mut ledgers = std::collections::HashMap::new();
        for id in ["first", "second", "third", "other"] {
            let meta = fixture.add(id, "codex", false).await;
            let ledger = Ledger::for_parent(store.clone(), &state.service_id, &meta).unwrap();
            ledgers.insert(id, ledger);
        }
        let request: Request = serde_json::from_value(serde_json::json!({
            "schema":1, "request_id":"review", "purpose":"review",
            "instruction":"Review the change", "context":{"scope":"current-worktree"},
            "access":"read-only", "conversation":{"mode":"fresh"}
        }))
        .unwrap();
        ledgers["first"]
            .admit("codex", &request, "call-1", "child-1", &Choice::explicit())
            .await
            .unwrap();
        state.hub.set_continued_from("second", Some("first".into()));
        state.hub.set_continued_from("third", Some("second".into()));
        let meta = |id: &str| state.hub.session_info(id).unwrap().meta;
        let inherited = super::ledger(state, &meta("third"), &ledgers["third"], "call-1")
            .await
            .unwrap()
            .expect("two hops back");
        assert!(inherited.inspect("call-1").await.unwrap().is_some());
        for (id, call) in [
            ("first", "call-1"),
            ("other", "call-1"),
            ("third", "call-2"),
        ] {
            assert!(
                super::ledger(state, &meta(id), &ledgers[id], call)
                    .await
                    .unwrap()
                    .is_none(),
                "{id} {call}"
            );
        }
    }
}
