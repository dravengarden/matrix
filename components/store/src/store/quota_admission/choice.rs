//! A person chooses a particular pair of snapshots. The first main commit
//! records that decision as a fence. The ledger then keeps the chosen rows
//! under a fresh generation or records their return. The last main commit
//! replaces the fence with the final owner and keeps a receipt. Until then
//! a restart can only resume the same choice with the same token.
use super::*;
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Keep {
    Main,
    Home,
}

/// Counts and digests show which tables differ without exposing account data.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Difference {
    pub accept: String,
    pub main: BTreeMap<String, (usize, String)>,
    pub home: Option<BTreeMap<String, (usize, String)>>,
    pub pending: Option<Keep>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Choice {
    generation: String,
    epochs: Epochs,
    main_digest: String,
    home_digest: String,
    report: Difference,
}

fn digest(value: impl Serialize) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&value)?)))
}

fn summary(rows: &Rows) -> Result<BTreeMap<String, (usize, String)>> {
    rows.iter()
        .map(|(name, list)| Ok((name.clone(), (list.len(), digest(list)?))))
        .collect()
}

fn home_rows<D: Back<Rows = Rows>>(db: &Connection) -> Result<(Generations, Option<Rows>)> {
    let status = Generations::home::<D>(db)?;
    let rows = status.moved.is_some().then(|| D::read(db)).transpose()?;
    Ok((status, rows))
}

async fn mark(db: &mut SqliteConnection, key: &str) -> Result<Option<String>> {
    Ok(sql::query_scalar(
        "SELECT request_hash FROM agent_api_operations
        WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
    )
    .bind(ledger_place::MARKS)
    .bind(key)
    .fetch_optional(db)
    .await?)
}

// Use the same reserved marks as the shared move, inside the main transaction
// that also withdraws schedules. There is no unfenced interval.
async fn replace(db: &mut SqliteConnection, key: &str, value: Option<&str>) -> Result<()> {
    sql::query(
        "DELETE FROM agent_api_operations
        WHERE owner_user_id=$1 AND parent_session_id='' AND operation_id=$2",
    )
    .bind(ledger_place::MARKS)
    .bind(key)
    .execute(&mut *db)
    .await?;
    if let Some(value) = value {
        sql::query(
            "INSERT INTO agent_api_operations
            (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
            VALUES ($1,'',$2,$3,0)",
        )
        .bind(ledger_place::MARKS)
        .bind(key)
        .bind(value)
        .execute(db)
        .await?;
    }
    Ok(())
}

const CHOOSING: &str = "choosing:";

async fn inspect<D: Back<Rows = Rows>>(
    group: Group,
    db: &mut SqliteConnection,
    ledger: &Ledger,
    epochs: Epochs,
) -> Result<Option<Choice>> {
    let main = Generations {
        moved: mark(db, D::NAME).await?,
        returned: mark(db, &witness::<D>()).await?,
        prepared: mark(db, &preparation::<D>()).await?,
    };
    let rows = group.read(db).await?;
    let main_digest = digest(&rows)?;
    if let Some(text) = main.moved.as_deref().and_then(|m| m.strip_prefix(CHOOSING)) {
        let pending: Choice = serde_json::from_str(text)?;
        if pending.epochs == epochs {
            ensure!(pending.main_digest == main_digest, "fenced rows changed");
            return Ok(Some(pending));
        }
    }
    let look = ledger.clone();
    let (home, entries) = tokio::task::spawn_blocking(move || {
        look.read(|db| {
            let tx = db.unchecked_transaction()?;
            home_rows::<D>(&tx)
        })
    })
    .await??;
    if home.verify(&main).is_ok() {
        return Ok(None);
    }
    let home_digest = digest((&home, &entries))?;
    let accept = digest((D::NAME, epochs, &main, &main_digest, &home_digest))?;
    Ok(Some(Choice {
        generation: uuid::Uuid::new_v4().simple().to_string(),
        epochs,
        main_digest,
        home_digest,
        report: Difference {
            accept,
            main: summary(&rows)?,
            home: entries.as_ref().map(summary).transpose()?,
            pending: None,
        },
    }))
}

fn decide<D: Back<Rows = Rows>>(
    tx: &CoreTx<'_, D>,
    group: Group,
    choice: &Choice,
    keep: Keep,
) -> Result<()> {
    let (home, rows) = home_rows::<D>(tx)?;
    let generation = &choice.generation;
    // A kill after this commit leaves the pending main mark intact.
    if keep == Keep::Main && home.moved.is_none() && home.returned.as_ref() == Some(generation) {
        return Ok(());
    }
    if keep == Keep::Home && home.moved.as_ref() == Some(generation) {
        let mut expected = choice
            .report
            .home
            .clone()
            .context("missing reviewed rows")?;
        for name in group.schedules() {
            expected.insert(
                (*name).to_owned(),
                (0, digest(Vec::<serde_json::Value>::new())?),
            );
        }
        ensure!(
            summary(&rows.context("missing chosen rows")?)? == expected,
            "chosen Home changed"
        );
        return Ok(());
    }
    ensure!(
        digest((&home, &rows))? == choice.home_digest,
        "Home changed since review"
    );
    for suffix in ["moved", "returned", "prepared"] {
        tx.execute(&format!("DELETE FROM core_{}_{suffix}", D::NAME), [])?;
    }
    match keep {
        Keep::Main => {
            tx.execute(
                &format!("INSERT INTO core_{}_returned VALUES(1,?)", D::NAME),
                [generation],
            )?;
        }
        Keep::Home => {
            let mut rows = rows.context("Home has no rows to choose")?;
            for name in group.schedules() {
                rows.get_mut(*name).context("missing schedules")?.clear();
            }
            D::write(tx, &rows, 0)?;
            tx.execute(
                &format!("UPDATE {} SET generation=?", D::TABLES[0]),
                [generation],
            )?;
            ensure!(D::read(tx)? == rows, "chosen Home rows differ");
        }
    }
    checkpoint("inside choice ledger commit")
}

async fn finish<D: Domain>(
    store: &Store,
    group: Group,
    choice: &Choice,
    keep: Keep,
    pending: &str,
) -> Result<()> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("SQLite required")
    };
    let mut tx = sql::immediate(&db.pool, "quota_admission::finish").await?;
    ensure!(
        mark(&mut tx, D::NAME).await?.as_deref() == Some(pending),
        "choice changed"
    );
    ensure!(
        digest(group.read(&mut tx).await?)? == choice.main_digest,
        "fenced rows changed"
    );
    replace(&mut tx, D::NAME, None).await?;
    for name in group.schedules() {
        sql::query(&format!("DELETE FROM {name}"))
            .execute(&mut *tx)
            .await?;
    }
    let generation = &choice.generation;
    replace(&mut tx, &preparation::<D>(), None).await?;
    replace(
        &mut tx,
        &witness::<D>(),
        (keep == Keep::Main).then_some(generation.as_str()),
    )
    .await?;
    if keep == Keep::Home {
        replace(&mut tx, D::NAME, Some(&format!("moved:{generation}"))).await?;
    }
    replace(
        &mut tx,
        &format!("{}_choice", D::NAME),
        Some(&serde_json::to_string(&serde_json::json!({
            "generation":generation, "epochs":choice.epochs, "keep":keep, "accept":choice.report.accept
        }))?),
    )
    .await?;
    checkpoint("inside choice main commit")?;
    sql::commit(tx).await?;
    checkpoint("after choice main commit")
}

struct Request<'a> {
    floor: &'a Path,
    writes: &'static [u32],
    keep: Keep,
    accept: &'a str,
}

async fn review<D: Back<Rows = Rows>>(
    group: Group,
    store: &Store,
    ledger: &Ledger,
    request: Option<Request<'_>>,
) -> Result<Option<Difference>> {
    let epochs = reviewed::<D>(store).await?;
    ensure!(epochs != (None, None), "no acknowledged restore");
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("SQLite required")
    };
    let Some(request) = request else {
        let mut tx = sql::begin(&db.pool).await?;
        let choice = inspect::<D>(group, &mut tx, ledger, epochs).await?;
        sql::rollback(tx).await?;
        return Ok(choice.map(|c| c.report));
    };
    let Request {
        floor,
        writes,
        keep,
        accept,
    } = request;
    ensure!(
        writes.contains(&D::FORMAT) && ledger_format::reader_floor(floor) >= D::FORMAT,
        "rollback_release_unverified"
    );
    fence::<D>(group, store).await?;
    let mut tx = sql::immediate(&db.pool, "quota_admission::choose").await?;
    let mut choice = inspect::<D>(group, &mut tx, ledger, epochs)
        .await?
        .context("no conflicting owners")?;
    ensure!(choice.report.accept == accept, "rows changed since review");
    ensure!(
        keep == Keep::Main || choice.report.home.is_some(),
        "Home has no rows to choose"
    );
    ensure!(
        choice.report.pending.is_none_or(|side| side == keep),
        "another choice is pending"
    );
    choice.report.pending = Some(keep);
    let pending = format!("{CHOOSING}{}", serde_json::to_string(&choice)?);
    replace(&mut tx, D::NAME, Some(&pending)).await?;
    checkpoint("before choice recorded")?;
    sql::commit(tx).await?;
    checkpoint("after choice recorded")?;
    let install = ledger.clone();
    tokio::task::spawn_blocking(move || install.install_core::<D>()).await??;
    let floor = floor.to_owned();
    let selected = choice.clone();
    ledger
        .core::<D, _>(WriteClass::Control, move |tx| {
            ledger_format::mark_as(tx, &floor, D::FORMAT, writes)?;
            decide::<D>(tx, group, &selected, keep)
        })
        .await?;
    checkpoint("after choice ledger commit")?;
    finish::<D>(store, group, &choice, keep, &pending).await?;
    locate::<D>(store, ledger).await?;
    Ok(None)
}

impl Group {
    async fn review(
        self,
        store: &Store,
        ledger: &Ledger,
        request: Option<Request<'_>>,
    ) -> Result<Option<Difference>> {
        let _guard = store.quota_admission.startup.lock().await;
        match self {
            Self::Resets => review::<Resets>(self, store, ledger, request).await,
            Self::Admission => review::<Admission>(self, store, ledger, request).await,
        }
    }

    /// Show a conflict after explicit acknowledgement, including a missing
    /// Home domain. A pending choice can only be resumed with its original token.
    pub async fn difference(self, store: &Store, ledger: &Ledger) -> Result<Option<Difference>> {
        self.review(store, ledger, None).await
    }

    /// Choose exactly the reviewed rows, or resume the recorded choice after
    /// a kill. Both reset schedules are withdrawn for either choice. If
    /// `difference` returns None after a lost answer, locate the final owner.
    /// A later release must first enable this writer.
    pub async fn settle(
        self,
        store: &Store,
        ledger: &Ledger,
        floor: &Path,
        keep: Keep,
        accept: &str,
    ) -> Result<()> {
        self.settle_as(store, ledger, floor, keep, accept, ledger_format::WRITES)
            .await
    }

    pub(super) async fn settle_as(
        self,
        store: &Store,
        ledger: &Ledger,
        floor: &Path,
        keep: Keep,
        accept: &str,
        writes: &'static [u32],
    ) -> Result<()> {
        self.review(
            store,
            ledger,
            Some(Request {
                floor,
                keep,
                accept,
                writes,
            }),
        )
        .await?;
        Ok(())
    }
}
