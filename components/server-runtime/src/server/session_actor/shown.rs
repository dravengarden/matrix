//! What clients see of a session actor: its rows, in the form that the Hub
//! gives them.
use std::collections::HashMap;

use anyhow::{Context as _, Result};

use super::{State, Text, dispatch::origin};
use crate::{
    actor_ledger::{Connection, LocalCas},
    core::{ActorRow, ActorRows},
    matrix_session_rules::session::{Delivery, Item, Kind, Stage},
    model::{Delivery as StoredDelivery, DraftSchedule, ExplicitSend, QueuedMessage},
    session_rows,
};

/// Texts by the item they belong to.
pub(super) type Texts = HashMap<String, Text>;

fn row(item: &Item) -> ActorRow {
    // A draft that a client saved of a prompt it could not deliver names that
    // prompt in its message ID. One that Matrix made has the ID of the prompt
    // itself, which may have arrived, so nobody may take it for a new one.
    let saved = (item.cmid.as_deref()).is_some_and(|cmid| cmid.starts_with(super::SAVED));
    let recovery = item.kind == Kind::Recovery;
    let schedule = item.schedule.as_ref().map(|at| DraftSchedule {
        fire_at_ms: at.at_ms,
        delivery: match at.delivery {
            Delivery::Queue => StoredDelivery::Back,
            Delivery::Front => StoredDelivery::Front,
        },
        scheduled_by: at.by.clone().map(origin),
    });
    let row = QueuedMessage {
        id: item.id.clone(),
        text: String::new(),
        content: Vec::new(),
        cmid: item.cmid.clone().filter(|_| !recovery || saved),
        schedule,
        origin: item.origin.clone().map(origin),
        initiator: item.by.clone().map(origin),
        explicit: item.request.as_ref().map(|request| ExplicitSend {
            command: request.command.clone(),
        }),
    };
    ActorRow::new(row, recovery)
}

/// The rows of the state, with those of their texts that are at hand.
pub(super) fn rows(state: &State, mut texts: Texts) -> ActorRows {
    let drafts = |offered: bool| -> Vec<_> {
        let drafts = state.drafts.iter();
        let these = drafts.filter(|item| state.is_offered(&item.id) == offered);
        these.map(row).collect()
    };
    let wakeup = state.wakeup.as_ref().map(|held| row(&held.item()));
    let mut rows = ActorRows {
        queue: state.queue.iter().map(row).collect(),
        drafts: drafts(false),
        offered: drafts(true).into_iter().chain(wakeup).collect(),
        sent: state.sent.as_ref().map(|sent| row(&sent.item)),
        editing: state.editing.as_ref().map(|open| open.id.clone()),
        editing_token: (state.editing.as_ref()).and_then(|open| open.token.clone()),
    };
    for row in rows.all_mut() {
        let steered = state.steered.iter().any(|it| it.id == row.item);
        row.in_use = steered || state.is_held(&row.item);
        if let Some(text) = texts.remove(&row.item) {
            row.give(text.text, text.content);
        }
    }
    let in_doubt = state.sent.as_ref().is_some_and(|sent| {
        // Nobody knows whether the agent has it, and somebody is looking for it.
        sent.stage == Stage::Unconfirmed || state.unshown()
    });
    if let Some(sent) = rows.sent.as_mut() {
        sent.in_doubt = in_doubt;
    }
    rows
}

/// Every text that the ledger has of this session.
///
/// # Errors
/// When one cannot be read.
pub(super) fn texts(db: &Connection, cas: &LocalCas, session: &str) -> Result<Texts> {
    let read = |item: String| {
        let json = session_rows::item(db, cas, session, &item)?;
        let text = serde_json::from_str(&json.context("an item has no text")?)?;
        Ok((item, text))
    };
    let ids = session_rows::item_ids(db, session)?;
    ids.into_iter().map(read).collect()
}
