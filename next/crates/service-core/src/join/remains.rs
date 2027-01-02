//! What a provider still keeps of a session that is deleted here for good: where
//! its conversations are, never what is in them. Nothing is deleted there.
//!
//! One row for each conversation, in an existing table under a key of its own.
//! The release before this one refuses every deletion next to a table that it
//! does not know, and leaves these rows alone.
use super::*;
use machine_link::View;
use rusqlite::{OptionalExtension, Transaction};
use std::collections::BTreeSet;

/// Also the most rows of earlier workers that are read, and of helpers.
const MOST: usize = 1000;
const KEY: &str = "provider-conversation";

/// A conversation of the session itself, or of a helper that its agent started.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Own,
    Helper,
}

#[derive(Serialize)]
struct Row<'a> {
    provider: &'a str,
    machine: Option<String>,
    /// As the service names it.
    account: &'a str,
    /// The directory of the account on the Machine.
    account_id: Option<&'a str>,
    session: &'a str,
    conversation: &'a str,
    kind: Kind,
    /// A copy can need this conversation of its source to be read at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<&'a str>,
    at: u64,
    /// There were more than are listed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    more: bool,
}

impl Joined {
    /// What is to be noted of a session before its deletion is decided.
    pub(super) fn remaining(&self, tx: &Transaction<'_>, s: &str) -> Result<Remaining> {
        let view = machine::view(tx, s)?;
        let first = view.as_ref().and_then(View::conversation_id);
        let (all, more) = found(tx, s, first)?;
        let first = first
            .map(|id| (id.to_owned(), Kind::Own))
            .or_else(|| all.into_iter().next());
        Ok(Remaining { view, first, more })
    }

    /// One of them in the commit that decides, however many there are. It says
    /// for the others what only the session knows.
    pub(super) fn note_remains(&self, tx: &Transaction<'_>, s: &str, of: &Remaining) -> Result<()> {
        self.write_remains(tx, s, of.view.as_ref(), of.first.as_ref(), of.more)
    }

    /// The others, before the rows go that name them.
    pub(super) fn note_rest(&self, s: &str) -> Result<()> {
        let prefix = format!("{KEY}\n{s}\n");
        let (first, all) = self.db.read_with(|tx| {
            if !tx.table_exists(None, "service_about_layout")? {
                return Ok((None, Vec::new()));
            }
            let first: Option<String> = tx
                .query_row(
                    "SELECT body FROM service_about_layout WHERE owner>?1 AND owner<?1||char(0x10ffff) LIMIT 1",
                    [&prefix],
                    |r| r.get(0),
                )
                .optional()?;
            Ok((first, found(tx, s, None)?.0))
        })?;
        let Some(first) = first else { return Ok(()) };
        let mut row: serde_json::Map<String, Value> = serde_json::from_str(&first)?;
        for some in all.chunks(256) {
            self.db.write_with(|tx| {
                let mut insert = tx.prepare(
                    "INSERT OR IGNORE INTO service_about_layout(owner,revision,request,body) VALUES(?,1,'',?)",
                )?;
                for (conversation, kind) in some {
                    row.insert("conversation".into(), json!(conversation));
                    row.insert("kind".into(), serde_json::to_value(kind)?);
                    insert.execute((format!("{prefix}{conversation}"), serde_json::to_string(&row)?))?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// A cleared session forgets this conversation long before it is deleted.
    pub(super) fn note_cleared(&self, tx: &Transaction<'_>, s: &str, view: &View) -> Result<()> {
        let Some(id) = view.conversation_id() else {
            return Ok(());
        };
        self.write_remains(tx, s, Some(view), Some(&(id.to_owned(), Kind::Own)), false)
    }

    fn write_remains(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        view: Option<&View>,
        of: Option<&(String, Kind)>,
        more: bool,
    ) -> Result<()> {
        let Some((conversation, kind)) = of else {
            return Ok(());
        };
        let reg = Self::registration_in(tx, s)?.context("unknown session")?;
        let account = reg.account().unwrap_or(&self.original);
        let machine = self.machine_of(tx, s, account)?;
        let base: Option<String> = tx
            .query_row(
                "SELECT thread FROM service_forks WHERE session=?",
                [s],
                |r| r.get(0),
            )
            .optional()?;
        let at = (self.now)();
        let row = Row {
            provider: &reg.provider,
            machine,
            account,
            account_id: view.map(|v| v.binding.launch.provider_account_id.as_str()),
            session: s,
            conversation,
            kind: *kind,
            base: base.as_deref(),
            at,
            more,
        };
        tx.execute(
            "INSERT INTO service_about_layout(owner,revision,request,body) VALUES(?,1,'',?)
             ON CONFLICT(owner) DO UPDATE SET body=excluded.body",
            (
                format!("{KEY}\n{s}\n{conversation}"),
                serde_json::to_string(&row)?,
            ),
        )?;
        Ok(())
    }

    fn machine_of(&self, tx: &Transaction<'_>, s: &str, account: &str) -> Result<Option<String>> {
        let own: Option<String> = tx
            .query_row(
                "SELECT machine FROM service_projects WHERE session=?",
                [s],
                |r| r.get(0),
            )
            .optional()?;
        if own.is_some() || !tx.table_exists(None, "service_routes")? {
            return Ok(own);
        }
        Ok(tx
            .query_row(
                "SELECT machine FROM service_routes WHERE scope=?",
                [account],
                |r| r.get(0),
            )
            .optional()?)
    }
}

/// The conversation that is noted first, and what the noting needs.
pub(super) struct Remaining {
    view: Option<View>,
    first: Option<(String, Kind)>,
    more: bool,
}

/// Conversations of earlier workers and of helpers, and whether there were more.
/// Each read names the session at the start of a primary key and ends after
/// `MOST` rows.
fn found(
    tx: &Transaction<'_>,
    s: &str,
    first: Option<&str>,
) -> Result<(Vec<(String, Kind)>, bool)> {
    let past = list(
        tx,
        "SELECT CASE WHEN json_valid(CAST(body AS TEXT)) THEN json_extract(CAST(body AS TEXT),'$.native') END
         FROM service_past_workers WHERE session=?1 LIMIT ?2",
        s,
    )?;
    // Each step is one seek, however much a helper wrote.
    let helpers = list(
        tx,
        "WITH RECURSIVE c(child) AS (SELECT min(child) FROM child_positions WHERE session=?1
         UNION ALL SELECT (SELECT min(child) FROM child_positions WHERE session=?1 AND child>c.child)
         FROM c WHERE c.child IS NOT NULL) SELECT child FROM c WHERE child IS NOT NULL LIMIT ?2",
        s,
    )?;
    let more = past.len() == MOST || helpers.len() == MOST;
    let mut own: BTreeSet<String> = first.map(str::to_owned).into_iter().collect();
    own.extend(past.into_iter().flatten());
    let helpers: Vec<_> = helpers
        .into_iter()
        .flatten()
        .filter(|id| !own.contains(id))
        .map(|id| (id, Kind::Helper))
        .collect();
    let own = own.into_iter().map(|id| (id, Kind::Own));
    Ok((own.chain(helpers).collect(), more))
}

fn list(tx: &Transaction<'_>, sql: &str, s: &str) -> Result<Vec<Option<String>>> {
    Ok(tx
        .prepare_cached(sql)?
        .query_map((s, MOST), |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
