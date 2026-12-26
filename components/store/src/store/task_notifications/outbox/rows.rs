//! Preserve the stored bytes of an advisory receipt, including its JSON.
//! A receipt with no caller stays in main. A missing execution for a living
//! caller is different: silently omitting it would change escalation.
use super::{
    Back, Connection, CoreTables as _, CoreTx, Domain, Outbox, Place, Result, Store, Table,
    delivery_present, delivery_ready, ensure, ensure_empty, handover, last_return, ledger_format,
    main_return, return_id, sql,
};
use crate::store::managed_calls::ledger::CallTables;
use anyhow::Context as _;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Clone, Default, PartialEq, serde::Serialize)]
pub(in crate::store) struct Rows {
    pub(super) intents: Vec<Value>,
    pub(super) receipts: Vec<Value>,
    pub(super) returned: Option<String>,
    // Only used while choosing or returning to Main.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) absent: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) purged: BTreeSet<String>,
}

const INTENTS: &str = "json_object('dedupe_key',dedupe_key,'owner_user_id',owner_user_id,
    'session_id',session_id,'category',category,'destination',destination,'marker',marker,
    'due_at_ms',due_at_ms,'expires_at_ms',expires_at_ms,'state',state,
    'expanded_at_ms',expanded_at_ms,'created_at_ms',created_at_ms)";
const RECEIPTS: &str =
    "json_object('execution_id',execution_id,'parent_session_id',parent_session_id,
    'execution_kind',execution_kind,'receipt_json',receipt_json,'created_at_ms',created_at_ms)";

fn rows(db: &Connection, query: &str) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(query)?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    rows.map(|text| Ok(serde_json::from_str(&text?)?)).collect()
}

async fn validate_receipts(store: &Store) -> Result<()> {
    let query = "SELECT r.execution_id,r.parent_session_id,r.execution_kind,
        EXISTS(SELECT 1 FROM sessions WHERE id=r.execution_id),
        EXISTS(SELECT 1 FROM managed_agent_calls WHERE call_id=r.execution_id
               AND parent_session_id=r.parent_session_id)
        FROM route_receipts r JOIN sessions s ON s.id=r.parent_session_id
        WHERE NOT (r.execution_kind='delegation' AND EXISTS(
            SELECT 1 FROM session_purges WHERE session_id=r.execution_id))";
    let all: Vec<(String, String, String, bool, bool)> =
        sql::query_as(query).fetch_all(&store.sqlite().pool).await?;
    let calls = store.stay::<CallTables>().await?;
    for (id, parent, kind, session, call) in all {
        let found = if kind == "delegation" {
            session
        } else if let Some(home) = calls.home() {
            let key = (id.clone(), parent);
            home.read::<CallTables, _>(move |db| {
                Ok(db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM core_calls_records WHERE call=? AND parent=?)",
                    [&key.0, &key.1],
                    |r| r.get::<_, bool>(0),
                )?)
            })
            .await?
        } else {
            call
        };
        ensure!(found, "route receipt {id} has no execution");
    }
    Ok(())
}

impl Domain for Outbox {
    const FORMAT: u32 = ledger_format::OUTBOX;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &[
        "notification_intents",
        "route_receipts",
        "notification_deliveries",
    ];
    const WITH_SESSION: bool = true;
    const COPY_IN_DOUBT: bool = true;
    const COMMAND: &'static str = "matrix operator home-domains";
    type Rows = Rows;

    fn main_tables() -> Vec<String> {
        Self::GUARDED
            .iter()
            .copied()
            .chain(["outbox_returned", "outbox_owed"])
            .map(String::from)
            .collect()
    }

    async fn condition(store: &Store) -> Result<crate::store::ledger_place::Condition> {
        // A move checks references. A person settling an older copy must
        // still be able to inspect and choose either side.
        validate_receipts(store).await?;
        Ok(Box::new(|_| Ok(())))
    }

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.outbox
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let pool = &store.sqlite().pool;
        let query = format!("SELECT {INTENTS} FROM notification_intents ORDER BY dedupe_key");
        let texts: Vec<String> = sql::query_scalar(&query).fetch_all(pool).await?;
        let mut intents: Vec<Value> = texts
            .iter()
            .map(|text| serde_json::from_str(text))
            .collect::<Result<_, _>>()?;
        // A restore choice must include unpaid causes, even if the other
        // file predates them. The shared join holds uncertain rows.
        if handover::installed(pool).await? {
            let query = format!(
                "SELECT {INTENTS} FROM
                (SELECT *, 'pending' AS state, NULL AS expanded_at_ms FROM outbox_owed)
                WHERE dedupe_key NOT IN (SELECT dedupe_key FROM notification_intents)"
            );
            for text in sql::query_scalar::<_, String>(&query)
                .fetch_all(pool)
                .await?
            {
                intents.push(serde_json::from_str(&text)?);
            }
            intents.sort_by(|a, b| a["dedupe_key"].as_str().cmp(&b["dedupe_key"].as_str()));
        }
        let query = format!(
            "SELECT {RECEIPTS}, EXISTS(SELECT 1 FROM sessions WHERE id=r.parent_session_id)
            AND NOT (r.execution_kind='delegation' AND EXISTS(
                SELECT 1 FROM session_purges WHERE session_id=r.execution_id))
            FROM route_receipts r ORDER BY execution_id"
        );
        let all: Vec<(String, bool)> = sql::query_as(&query).fetch_all(pool).await?;
        let skipped = all.iter().filter(|(_, parent)| !parent).count();
        tracing::info!(
            skipped,
            "route receipts with absent parent or purged child kept in main"
        );
        let receipts = all
            .into_iter()
            .filter(|(_, parent)| *parent)
            .map(|(text, _)| serde_json::from_str(&text))
            .collect::<Result<_, _>>()?;
        Ok(Rows {
            intents,
            receipts,
            absent: BTreeSet::new(),
            purged: BTreeSet::new(),
            returned: main_return(pool).await?,
        })
    }

    fn read(db: &Connection) -> Result<Rows> {
        Ok(Rows {
            intents: rows(
                db,
                &format!("SELECT {INTENTS} FROM core_outbox_intents ORDER BY dedupe_key"),
            )?,
            receipts: rows(
                db,
                &format!("SELECT {RECEIPTS} FROM core_outbox_routes ORDER BY execution_id"),
            )?,
            absent: BTreeSet::new(),
            purged: BTreeSet::new(),
            returned: last_return(db)?,
        })
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, at: i64) -> Result<()> {
        ensure_empty(tx)?;
        ensure!(
            last_return(tx)? == rows.returned,
            "outbox return generation mismatch"
        );
        for row in &rows.intents {
            tx.execute(
                "INSERT INTO core_outbox_intents SELECT
                json_extract(?1,'$.dedupe_key'),json_extract(?1,'$.owner_user_id'),
                json_extract(?1,'$.session_id'),json_extract(?1,'$.category'),
                json_extract(?1,'$.destination'),json_extract(?1,'$.marker'),
                json_extract(?1,'$.due_at_ms'),json_extract(?1,'$.expires_at_ms'),
                json_extract(?1,'$.state'),json_extract(?1,'$.expanded_at_ms'),
                json_extract(?1,'$.created_at_ms')",
                [row.to_string()],
            )?;
        }
        for row in &rows.receipts {
            tx.execute(
                "INSERT INTO core_outbox_routes SELECT
                json_extract(?1,'$.execution_id'),json_extract(?1,'$.parent_session_id'),
                json_extract(?1,'$.execution_kind'),json_extract(?1,'$.receipt_json'),
                json_extract(?1,'$.created_at_ms')",
                [row.to_string()],
            )?;
        }
        if rows
            .intents
            .iter()
            .any(|row| row["state"] == "pending" && row["expanded_at_ms"].is_null())
        {
            delivery_present(tx)?;
        }
        tx.execute(
            "INSERT INTO core_outbox_moved(singleton,at_ms) VALUES(1,?)",
            [at],
        )?;
        Ok(())
    }
}

impl Back for Outbox {
    const TABLES: &'static [&'static str] = &[
        "core_outbox_intents",
        "core_outbox_routes",
        "core_outbox_moved",
    ];
    const IMMUTABLE: &'static [&'static str] = &["route_receipts"];

    fn for_main(db: &Connection) -> Result<Rows> {
        super::calls::work_absent(db)?;
        delivery_ready(db)?;
        let mut rows = Self::read(db)?;
        rows.returned = Some(return_id(db)?);
        Ok(rows)
    }

    async fn prepare_return(
        store: &Store,
        home: Option<std::path::PathBuf>,
        mut rows: Rows,
    ) -> Result<Rows> {
        use crate::store::ledger_place::{Settle, copies::write_copy};

        let pending: bool = sql::query_scalar("SELECT EXISTS(SELECT 1 FROM outbox_owed)")
            .fetch_one(&store.sqlite().pool)
            .await?;
        ensure!(!pending, "outbox received another cause during return");
        (rows.absent, rows.purged) = rows.missing_sessions(store).await?;
        let omitted = rows.take_excluded();
        if omitted.intents.is_empty() && omitted.receipts.is_empty() {
            return Ok(rows);
        }
        let home = home.context("missing Home for outbox return evidence")?;
        let path = tokio::task::spawn_blocking(move || {
            let copy = json!({
                "domain": Self::NAME,
                "at_ms": chrono::Utc::now().timestamp_millis(),
                "operation": "return",
                "loses": Self::loses(&Rows::default(), &[&omitted]),
                "home": omitted,
            });
            write_copy(&home, Self::NAME, copy)
        })
        .await??;
        tracing::warn!(copy = %path.display(), "outbox rows with missing sessions are only in the return copy");
        Ok(rows)
    }

    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        let mut tables = rows.evidence();
        tables.push(Table {
            name: "outbox_returned",
            key: &["singleton"],
            kept: &[],
            rows: vec![json!({"singleton":1,"generation":rows.returned})],
        });
        Ok(tables)
    }
}

impl Rows {
    pub(super) fn evidence(&self) -> Vec<Table> {
        vec![
            Table {
                name: "notification_intents",
                key: &["dedupe_key"],
                kept: &[],
                rows: self.intents.clone(),
            },
            Table {
                name: "route_receipts",
                key: &["execution_id"],
                kept: &[],
                rows: self.receipts.clone(),
            },
        ]
    }
}
