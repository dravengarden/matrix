//! The child conversations that a transcript names.

use std::collections::{BTreeSet, HashSet};
use std::ops::ControlFlow;

use anyhow::{Context as _, Result, ensure};
use tokio::task::spawn_blocking;

use crate::actor_ledger::Connection;
use crate::file_origin::has_table;
use crate::store::managed_calls::ledger::{CallTables, reads};
use crate::store::observed_sql as sql;
use crate::store::session_fence::MARK;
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

/// What the ledger says of the bindings that it has.
#[derive(Default)]
struct InLedger {
    /// A session has or had the conversation. One that it cleared counts too, until its
    /// purge: its session can be in the Trash.
    named: bool,
    /// The sessions with an agent of the Provider. Their rows in the main Store can name
    /// another one. Which Machine and account they have is not asked.
    sessions: Vec<String>,
}

fn in_ledger(db: &Connection, conversation: &str, provider: &str) -> Result<InLedger> {
    if !has_table(db, "core_session_bindings")? || !has_table(db, "core_session_details")? {
        return Ok(InLedger::default());
    }
    let named = "SELECT EXISTS(SELECT 1 FROM core_session_natives WHERE native_id=?1) \
                 OR EXISTS(SELECT 1 FROM core_session_bindings WHERE native_id=?1)";
    // A large value is not in the row, and is taken for one that matches.
    let sessions = "SELECT DISTINCT session_id FROM core_session_details \
         WHERE (part='frozen' AND key='provider' AND (body IS NULL OR body=json_quote(?1))) \
            OR (part='agent' AND (body IS NULL OR json_extract(body,'$.provider')=?1)) \
         ORDER BY session_id";
    let mut query = db.prepare(sessions)?;
    let sessions = query.query_map([provider], |row| row.get(0))?;
    Ok(InLedger {
        named: db.query_row(named, [conversation], |row| row.get(0))?,
        sessions: sessions.collect::<rusqlite::Result<_>>()?,
    })
}

impl Store {
    /// Without the ledger nobody knows what the sessions use that have moved to it.
    async fn ledger_references(&self, target: &Target) -> Result<InLedger> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(InLedger::default());
        };
        let Some(ledger) = self.moved.sessions.ledger().cloned() else {
            let left: bool = sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM settings WHERE substr(key,1,length($1))=$1)",
            )
            .bind(MARK)
            .fetch_one(&db.pool)
            .await
            .context("look for sessions that have left the main Store")?;
            ensure!(
                !left,
                "the ledger with the bindings of sessions is not open"
            );
            return Ok(InLedger::default());
        };
        let (conversation, provider) = (target.conversation.clone(), target.provider.clone());
        spawn_blocking(move || ledger.read(|db| in_ledger(db, &conversation, &provider)))
            .await?
            .context("ask the ledger who uses a native conversation")
    }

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
        let mut moved = Moved::default();
        let ledger = self.ledger_references(target).await?;
        moved.named = ledger.named;
        let mut asked = self.moved_among(sessions).await?;
        for session in ledger.sessions {
            if !asked.contains(&session) {
                asked.push(session);
            }
        }
        for session in asked {
            if !moved.named {
                let mut rows = self.transcript(&session).await?;
                moved.named = names_child(&mut rows, &target.conversation).await?;
            }
            moved.sessions.insert(session);
        }
        if let Some(home) = self.stay::<CallTables>().await?.home() {
            let source = source.to_owned();
            let read = home.read::<CallTables, _>(move |db| reads::engages(db, &source));
            moved.called = Some(read.await?);
        }
        Ok(moved)
    }
}
