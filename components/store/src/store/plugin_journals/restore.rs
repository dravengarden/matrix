//! Explicit repair at an exclusive start. Hold the main writer from comparison
//! through publication. The Home decision changes the pair first, so a crash
//! leaves either the old refusal, a resumable refusal, or the complete choice.
use super::*;
use crate::store::ledger_place::MARKS;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Keep {
    Main,
    Home,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreState {
    pub main_token: Option<String>,
    pub main_mark: Option<String>,
    pub main_digest: String,
    pub home_token: Option<String>,
    pub home_previous: Option<String>,
    pub home_generation: Option<String>,
    pub home_digest: String,
}

fn pool(store: &Store) -> Result<&sqlx::SqlitePool> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("only SQLite plugin journals move")
    };
    Ok(&db.pool)
}

async fn mark(db: &mut sqlx::SqliteConnection, key: &str) -> Result<Option<String>> {
    Ok(sql::query_scalar(
        "SELECT request_hash FROM agent_api_operations
        WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
    )
    .bind(MARKS)
    .bind(key)
    .fetch_optional(db)
    .await?)
}

fn home(
    db: &Connection,
    main: &Rows,
    token: Option<String>,
    mark: Option<String>,
) -> Result<(RestoreState, Rows)> {
    let pair = if says(db, "core_plugin_journals_pair")? == Some(true) {
        db.query_row(
            "SELECT token,previous FROM core_plugin_journals_pair",
            [],
            |r| Ok((Some(r.get(0)?), r.get(1)?)),
        )?
    } else {
        (None, None)
    };
    let (generation, rows) = if says(db, "core_plugin_journals_moved")? == Some(true) {
        let generation: String = db.query_row(
            "SELECT generation FROM core_plugin_journals_moved",
            [],
            |r| r.get(0),
        )?;
        ensure!(
            !generation.is_empty() && pair.0.is_some(),
            "incomplete Home witness"
        );
        (Some(generation), Tables::read(db)?)
    } else {
        ensure!(
            says(db, "core_plugin_journals_rows")? != Some(true),
            "orphan journal rows"
        );
        (None, Rows::default())
    };
    let state = RestoreState {
        main_token: token,
        main_mark: mark,
        main_digest: main.digest()?,
        home_token: pair.0,
        home_previous: pair.1,
        home_generation: generation,
        home_digest: rows.digest()?,
    };
    Ok((state, rows))
}

/// Read the exact evidence to show a person before choosing a copy. Does not
/// acknowledge a restore, prepare either file or run operation recovery.
///
/// # Errors
/// Unreadable or invalid journal evidence.
pub async fn inspect_restore(store: &Store, ledger: &Ledger) -> Result<RestoreState> {
    let _guard = store.plugin_journals.transfer.lock().await;
    let mut tx = sql::begin(pool(store)?).await?;
    let token = mark(&mut tx, PAIR).await?;
    let moved = mark(&mut tx, Tables::NAME).await?;
    let main = Rows::main(&mut tx).await?;
    sql::commit(tx).await?;
    main.decode()?;
    let look = ledger.clone();
    spawn_blocking(move || {
        look.read(|db| {
            let snapshot = db.unchecked_transaction()?;
            let (state, _) = home(&snapshot, &main, token, moved)?;
            Ok(state)
        })
    })
    .await?
}

/// Bind a new pair to this exact reviewed choice. On a retry after the Home
/// commit, only the resulting witness and contents can stand in for the old
/// Home. The main comparison is still required in full.
fn decision(seen: &RestoreState, keep: Keep) -> Result<String> {
    let input = serde_json::to_vec(&("plugin_journals_restore_v1", keep, seen))?;
    let hash = format!("{:x}", Sha256::digest(input));
    Ok(hash[..32].to_owned())
}

fn decide(
    tx: &CoreTx<'_, Tables>,
    main: &Rows,
    seen: &RestoreState,
    keep: Keep,
    token: &str,
) -> Result<()> {
    let (now, rows) = home(tx, main, seen.main_token.clone(), seen.main_mark.clone())?;
    let mut committed = seen.clone();
    committed.home_token = Some(token.to_owned());
    committed.home_previous = committed.home_token.clone();
    if keep == Keep::Main {
        committed.home_generation = None;
        committed.home_digest = Rows::default().digest()?;
    }
    if now == committed {
        return Ok(());
    }
    ensure!(&now == seen, "reviewed Home changed");
    let mismatch = check_pair(tx, seen.main_token.as_deref(), seen.main_mark.is_some()).is_err();
    let same_move = match (&seen.main_mark, &seen.home_generation) {
        (None, None) => true,
        (Some(mark), Some(id)) => mark == &format!("moved:{id}") || mark == &format!("moving:{id}"),
        _ => false,
    };
    ensure!(
        mismatch || !same_move,
        "no restored journals to acknowledge"
    );
    match keep {
        Keep::Home => {
            ensure!(
                seen.home_generation.is_some() && rows.covers(main),
                "Home lacks main evidence"
            );
        }
        Keep::Main => {
            ensure!(main.covers(&rows), "main lacks Home evidence");
            release_objects(tx)?;
            for table in Tables::TABLES {
                tx.execute(&format!("DELETE FROM {table}"), [])?;
            }
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO core_plugin_journals_pair VALUES(1,?1,?1)",
        [token],
    )?;
    checkpoint("inside restore decision")
}

/// Apply only the choice and state a person reviewed. Retry an interrupted
/// action with the same arguments. No plugin or session command is involved.
///
/// # Errors
/// Refuses an unverified writer, changed witnesses or rows, or a choice that
/// would lose any evidence. Reconcile conflicting evidence before choosing.
pub async fn acknowledge_restore(
    store: &Store,
    ledger: &Ledger,
    floor: &Path,
    keep: Keep,
    seen: &RestoreState,
) -> Result<()> {
    repair(store, ledger, floor, keep, seen, ledger_format::WRITES).await
}

pub(super) async fn repair(
    store: &Store,
    ledger: &Ledger,
    floor: &Path,
    keep: Keep,
    seen: &RestoreState,
    writes: &'static [u32],
) -> Result<()> {
    ensure!(
        writes.contains(&PLUGIN_JOURNALS) && ledger_format::reader_floor(floor) >= PLUGIN_JOURNALS,
        "rollback_release_unverified"
    );
    let _guard = store.plugin_journals.transfer.lock().await;
    let token = decision(seen, keep)?;
    let moved = match keep {
        Keep::Main => None,
        Keep::Home => Some(format!(
            "moved:{}",
            seen.home_generation.as_deref().context("no Home journal")?
        )),
    };
    let install = ledger.clone();
    spawn_blocking(move || install.install_core::<Tables>()).await??;
    store
        .fence_moved::<Tables>(&NAMES, &["INSERT", "UPDATE", "DELETE"])
        .await?;
    checkpoint("before restore comparison")?;
    let mut tx = sql::immediate(pool(store)?, "plugin_journals::restore").await?;
    let main = Rows::main(&mut tx).await?;
    main.decode()?;
    ensure!(
        mark(&mut tx, PAIR).await? == seen.main_token
            && mark(&mut tx, Tables::NAME).await? == seen.main_mark
            && main.digest()? == seen.main_digest,
        "reviewed main Store changed"
    );
    let (approved, next, floor) = (seen.clone(), token.clone(), floor.to_owned());
    ledger
        .core::<Tables, _>(WriteClass::Control, move |db| {
            ledger_format::mark_as(db, &floor, PLUGIN_JOURNALS, writes)?;
            decide(db, &main, &approved, keep, &next)
        })
        .await?;
    checkpoint("after restore decision")?;
    sql::query(
        "DELETE FROM agent_api_operations WHERE owner_user_id=$1 AND parent_session_id=''
        AND operation_id IN ($2,$3)",
    )
    .bind(MARKS)
    .bind(PAIR)
    .bind(Tables::NAME)
    .execute(&mut *tx)
    .await?;
    checkpoint("inside restore publication")?;
    for (key, value) in [(PAIR, Some(token)), (Tables::NAME, moved)] {
        if let Some(value) = value {
            sql::query(
                "INSERT INTO agent_api_operations
                (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
                VALUES ($1,'',$2,$3,0)",
            )
            .bind(MARKS)
            .bind(key)
            .bind(value)
            .execute(&mut *tx)
            .await?;
        }
    }
    sql::commit(tx).await?;
    checkpoint("after restore publication")
}
