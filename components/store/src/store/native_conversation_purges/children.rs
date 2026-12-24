//! The child conversations that a transcript names.

use std::collections::{BTreeSet, HashSet};
use std::ops::ControlFlow;

use anyhow::{Context as _, Result};

use crate::store::managed_calls::ledger::{CallTables, reads};
use crate::store::observed_sql as sql;
use crate::store::transcript_steps::Segments;
use crate::store::transcripts::{Find, Kind, Transcript};
use crate::store::{StorageBackend, Store};
use crate::transcript_anchors::{SUBAGENT_PREFIX, SUBAGENT_UPDATE};

const ROWS: Find<'static> = Find {
    range: 0..u64::MAX,
    kinds: &[Kind::Update(SUBAGENT_UPDATE)],
    cmid: None,
    order: crate::store::transcripts::Order::Oldest,
    limit: usize::MAX,
    bytes: usize::MAX,
    row_bytes: 0,
};
const ANCHORS: usize = 256;

/// The number of an agent and the ID of its child, as the transcript has it.
pub(in crate::store) type Children = BTreeSet<(i32, String)>;

pub(in crate::store) async fn named_children(
    rows: &mut Transcript<'_>,
    segments: &Segments,
) -> Result<Children> {
    let mut children = Children::new();
    let mut from = 0;
    loop {
        let anchored = rows.anchored(SUBAGENT_PREFIX, from, ANCHORS).await?;
        for (key, row) in &anchored {
            let child = key.strip_prefix(SUBAGENT_PREFIX).unwrap_or(key);
            children.insert((segments.agent(row.seq), child.to_owned()));
        }
        let Some((_, last)) = anchored.last().filter(|_| anchored.len() == ANCHORS) else {
            break;
        };
        from = last.seq.saturating_add(1);
    }
    rows.each(ROWS, |row| {
        if let Some(child) = row.text("/update/sessionId") {
            children.insert((segments.agent(row.seq), child.to_owned()));
        }
        ControlFlow::Continue(())
    })
    .await?;
    Ok(children)
}

/// The same without the agents: every child of which [`names_child`] says yes.
pub(in crate::store) async fn children_named(rows: &mut Transcript<'_>) -> Result<HashSet<String>> {
    let children = named_children(rows, &Segments(Vec::new())).await?;
    Ok(children.into_iter().map(|(_, child)| child).collect())
}

pub(super) async fn names_child(rows: &mut Transcript<'_>, child: &str) -> Result<bool> {
    let key = format!("{SUBAGENT_PREFIX}{child}");
    if rows.anchor(&key).await?.is_some() {
        return Ok(true);
    }
    let mut named = false;
    rows.each(ROWS, |row| {
        named = row.text("/update/sessionId") == Some(child);
        if named {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    })
    .await?;
    Ok(named)
}

/// A conversation with the machine, provider and account it belongs to.
#[derive(sqlx::FromRow)]
pub(super) struct Target {
    pub(super) machine: String,
    pub(super) provider: String,
    pub(super) account: String,
    pub(super) conversation: String,
}

/// What the sessions of a target's scope say that a transaction of the main
/// Store cannot read.
#[derive(Default)]
pub(super) struct Moved {
    pub(super) sessions: HashSet<String>,
    /// One of them names the conversation.
    pub(super) named: bool,
    /// Whether a call of the ledger that is not over belongs to the source session.
    /// `None` while the main Store has the calls.
    pub(super) called: Option<bool>,
}

impl Store {
    pub(super) async fn moved_references(&self, target: &Target, source: &str) -> Result<Moved> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(Moved::default());
        };
        let sessions = sql::query_scalar(
            "SELECT DISTINCT s.id FROM sessions s JOIN session_agents a ON a.session_id = s.id \
             WHERE s.machine_id = $1 AND a.provider = $2 AND a.provider_account_id = $3",
        )
        .bind(&target.machine)
        .bind(&target.provider)
        .bind(&target.account)
        .fetch_all(&db.pool)
        .await
        .context("list the sessions of a native conversation's scope")?;
        let sessions = self.moved_among(sessions).await?;
        let named = self.moved_sessions_name(&sessions, &target.conversation);
        let mut moved = Moved {
            named: named.await?,
            sessions: sessions.into_iter().collect(),
            called: None,
        };
        if let Some(home) = self.stay::<CallTables>().await?.home() {
            let source = source.to_owned();
            let read = home.read::<CallTables, _>(move |db| reads::engages(db, &source));
            moved.called = Some(read.await?);
        }
        Ok(moved)
    }
}
