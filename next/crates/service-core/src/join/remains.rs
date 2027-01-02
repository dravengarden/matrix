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

/// The conversation of this view when it began after a clear or a renewal. It
/// then needs nothing of the source that the session was copied from.
fn fresh(tx: &Transaction<'_>, s: &str, view: Option<&View>) -> Result<Option<String>> {
    let Some(id) = view.and_then(View::conversation_id) else {
        return Ok(None);
    };
    Ok((renewal::context_start(tx, s)? > 0).then(|| id.to_owned()))
}

impl Joined {
    /// Before the rows of the session go, in the same commit. Each read names
    /// the session at the start of a primary key and ends after `MOST` rows.
    pub(super) fn note_remains(&self, tx: &Transaction<'_>, s: &str) -> Result<()> {
        let view = machine::view(tx, s)?;
        let mut own = BTreeSet::new();
        own.extend(
            view.as_ref()
                .and_then(|v| v.conversation_id())
                .map(str::to_owned),
        );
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
        let fresh = fresh(tx, s, view.as_ref())?;
        own.extend(past.into_iter().flatten());
        let helpers = helpers.into_iter().flatten().filter(|id| !own.contains(id));
        let all: Vec<_> = own
            .iter()
            .map(|id| (id.clone(), Kind::Own, fresh.as_ref() != Some(id)))
            .chain(helpers.map(|id| (id, Kind::Helper, false)))
            .collect();
        self.write_remains(tx, s, view.as_ref(), &all, more)
    }

    /// A cleared or renewed session forgets this conversation long before it is
    /// deleted. This comes before the new beginning is written.
    pub(super) fn note_cleared(&self, tx: &Transaction<'_>, s: &str, view: &View) -> Result<()> {
        let Some(id) = view.conversation_id() else {
            return Ok(());
        };
        let copied = fresh(tx, s, Some(view))?.is_none();
        self.write_remains(
            tx,
            s,
            Some(view),
            &[(id.to_owned(), Kind::Own, copied)],
            false,
        )
    }

    fn write_remains(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        view: Option<&View>,
        all: &[(String, Kind, bool)],
        more: bool,
    ) -> Result<()> {
        if all.is_empty() {
            return Ok(());
        }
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
        for (conversation, kind, copied) in all {
            let row = Row {
                provider: &reg.provider,
                machine: machine.clone(),
                account,
                account_id: view.map(|v| v.binding.launch.provider_account_id.as_str()),
                session: s,
                conversation,
                kind: *kind,
                base: base.as_deref().filter(|_| *copied),
                at,
                more,
            };
            // What a clear noted knew more: the place and the beginning of then.
            tx.execute(
                "INSERT INTO service_about_layout(owner,revision,request,body) VALUES(?,1,'',?)
                 ON CONFLICT(owner) DO NOTHING",
                (
                    format!("{KEY}\n{s}\n{conversation}"),
                    serde_json::to_string(&row)?,
                ),
            )?;
        }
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

fn list(tx: &Transaction<'_>, sql: &str, s: &str) -> Result<Vec<Option<String>>> {
    Ok(tx
        .prepare_cached(sql)?
        .query_map((s, MOST), |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
