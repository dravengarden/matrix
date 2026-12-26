//! The dock polls a private HTTP projection. No additional websocket frame.
use anyhow::Result;
use serde_json::{Value, json};

use crate::{
    core::{
        Envelope, Hub,
        activity_preview::{EVENTS, activity_preview},
    },
    product_auth::ProductPrincipal,
    store::{
        Store,
        transcripts::{Find, Order},
    },
};

/// The last committed sequence is the version, absent for an empty history.
/// Do not reconstruct a preview across a malformed event or a change of owner.
pub(in crate::server) async fn preview(
    store: &Store,
    hub: &Hub,
    principal: &ProductPrincipal,
    id: &str,
) -> Result<Option<(Option<u64>, Value)>> {
    let visible = || {
        hub.session_row(id).filter(|meta| {
            matrix_server_auth::server::principal_can_see_session_meta(principal, meta)
        })
    };
    let Some(before) = visible() else {
        return Ok(None);
    };
    let mut transcript = store.transcript(id).await?;
    let tail = transcript
        .find(&Find {
            order: Order::Newest,
            limit: EVENTS,
            ..Find::default()
        })
        .await?;
    let version = tail.first().map(|row| row.seq);
    let events = tail
        .into_iter()
        .rev()
        .map(|row| {
            Ok(Envelope {
                session_id: id.to_owned(),
                seq: row.seq,
                event: serde_json::from_value(row.payload)?,
                cmid: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if visible().is_none_or(|now| now.owner_user_id != before.owner_user_id) {
        return Ok(None);
    }
    Ok(Some((
        version,
        json!({"activity_preview": activity_preview(&events)}),
    )))
}
