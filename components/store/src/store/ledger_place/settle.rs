//! A person says which store is right, after nobody could tell where a domain is.
//!
//! The main Store and the ledger are then from different times, or the ledger is gone.
//! The domain stays unavailable until somebody has seen what each choice loses and has
//! chosen. Whatever is chosen, what protects an account or a Machine is kept from both
//! sides. A crash at any point leaves the domain unavailable, or settled. The main Store
//! notes each choice before anything changes, with the generation of the ledger's rows.
//! `model_tests.rs` has a small domain with all of it.
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    Arc, DROP_MARK, Domain, Home, MARKS, MOVED, PUT_MARK, Source, StorageBackend, Store,
    UNREADABLE, deal_with_restores, generation, has, move_mark, moved_table, open_read_only, sql,
};
use crate::actor_ledger::{CoreTx, WriteClass};

/// Which rows go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    Main,
    Home,
}

const REPAIR: &str = "The ledger file cannot be read, so nobody can choose yet. Repair or \
     restore it. If it is lost for good, put it aside, restart, and look again.";
const NO_LEDGER: &str = "The ledger that this Controller finds has no such rows. If they ever \
     moved into a ledger, everything that was written there since is lost. Look for that \
     ledger first.";
const TO_MAIN: &str = "Goes on with the rows of the main Store. What only the ledger has is \
     lost; `loses` names it.";
const TO_HOME: &str = "Goes on with the rows of the ledger. What only the main Store has is \
     lost; `loses` names it.";

/// A domain with a choice between both stores.
pub(in crate::store) trait Settle: Domain {
    /// What `join` has to know besides the rows.
    type With: Send + Sync;

    /// What holds after either choice, for the person who chooses.
    const AFTER: &'static str;

    /// The `kept` rows, with all that protects from the `other` ones, if there are any.
    /// An error refuses the choice, and nothing has changed: that is the answer as long
    /// as something in these rows is still running, or its end is not certain.
    fn join(kept: Self::Rows, other: Option<&Self::Rows>, with: &Self::With) -> Result<Self::Rows>;
    /// What a person has to know about the rows of one side, without a secret. A choice
    /// is refused if this has changed.
    fn facts(rows: &Self::Rows) -> Value;
    /// What is gone from `other` once `kept` goes on.
    fn loses(kept: &Self::Rows, other: &Self::Rows) -> Value;
    /// Give the main Store these rows. They are its own ones, changed and added to. Not
    /// called if `join` has left them as they were.
    fn change_main(
        db: &mut sqlx::SqliteConnection,
        rows: &Self::Rows,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Remove every row, and the one in `core_<NAME>_moved`, with all that the ledger
    /// still wanted to do for them.
    fn clear(tx: &CoreTx<'_, Self>) -> Result<()>;
}

/// Both sides, as they are now.
struct Both<D: Domain> {
    mark: Option<String>,
    main: D::Rows,
    /// With the generation of the move that brought them.
    home: Option<(String, D::Rows)>,
}

impl<D: Settle> Both<D> {
    fn accept(&self) -> Result<String> {
        let home = self.home.as_ref();
        let home = home.map(|(generation, rows)| (generation, D::facts(rows)));
        let seen = json!([D::NAME, self.mark, D::facts(&self.main), home]);
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(&seen)?))
    }
}

/// The key in `settings` of the last choice. The name of the domain follows.
const CHOICE: &str = "home_domain_choice:";

fn in_ledger<D: Domain>(db: &Connection) -> Result<Option<(String, D::Rows)>> {
    let tx = db.unchecked_transaction()?;
    if !has::<D>(&tx)? {
        return Ok(None);
    }
    Ok(Some((generation(&tx, D::NAME)?, D::read(&tx)?)))
}

impl Store {
    /// `Err` inside if the ledger cannot be read.
    async fn both_sides<D: Settle>(&self) -> Result<Result<Both<D>>> {
        let (home, ledger) = (D::place(self).looked(), D::place(self).opened());
        let there = spawn_blocking(move || match (ledger, home) {
            (Some(ledger), _) => ledger.read(in_ledger::<D>),
            (None, Some(home)) => open_read_only(&home)?.map_or(Ok(None), |db| in_ledger::<D>(&db)),
            (None, None) => Ok(None),
        });
        let home = match there.await? {
            Ok(home) => home,
            Err(error) => return Ok(Err(error)),
        };
        Ok(Ok(Both {
            mark: self.moved_mark::<D>().await?,
            main: D::read_main(self).await?,
            home,
        }))
    }

    /// What a person has to choose from, `None` while there is nothing to choose.
    /// `accept` stands for exactly these rows. Works without an open Home.
    pub(in crate::store) async fn doubt<D: Settle>(&self) -> Result<Option<Value>> {
        // A ledger that can be read again may answer without a choice.
        let _ = self.stay::<D>().await;
        let place = D::place(self).source.read().await;
        let (Source::Lost(reason) | Source::Unreadable { reason, .. }) = &*place else {
            return Ok(None);
        };
        let mut shown = json!({"reason": &**reason, "files": self.origins().report()});
        // One that broke off, if this place is still in doubt because of it.
        shown["last_choice"] = self.last_choice::<D>().await?.unwrap_or_default();
        let both = match self.both_sides::<D>().await? {
            Ok(both) => both,
            Err(error) => {
                shown["reason"] = format!("{error:#}").into();
                shown["next"] = REPAIR.into();
                return Ok(Some(shown));
            }
        };
        shown["accept"] = both.accept()?.into();
        shown["after"] = D::AFTER.into();
        let main = D::facts(&both.main);
        if let Some((_, home)) = &both.home {
            let (left, right) = (D::loses(&both.main, home), D::loses(home, &both.main));
            shown["main"] = json!({"rows": main, "text": TO_MAIN, "loses": left});
            shown["home"] = json!({"rows": D::facts(home), "text": TO_HOME, "loses": right});
        } else {
            shown["main"] = json!({"rows": main, "text": NO_LEDGER});
            shown["home"] = Value::Null;
        }
        Ok(Some(shown))
    }

    /// What a person has chosen last: the side, the generation of the ledger's rows,
    /// `accept` and the time. It says nothing about whether the choice was completed.
    pub(in crate::store) async fn last_choice<D: Settle>(&self) -> Result<Option<Value>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(None);
        };
        let choice: Option<String> = sql::query_scalar("SELECT value FROM settings WHERE key=$1")
            .bind(format!("{CHOICE}{}", D::NAME))
            .fetch_optional(&db.pool)
            .await?;
        choice
            .map(|choice| Ok(serde_json::from_str(&choice)?))
            .transpose()
    }

    async fn note_choice<D: Settle>(&self, choice: Value) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let query = "INSERT INTO settings(key, value) VALUES($1, $2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value";
        let query = sql::query(query).bind(format!("{CHOICE}{}", D::NAME));
        query.bind(choice.to_string()).execute(&db.pool).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the choice is noted")?;
        Ok(())
    }

    /// Go on with one side. `accept` is what `doubt` said, so nobody chooses without
    /// having seen it.
    ///
    /// # Errors
    /// When nothing is in doubt, the rows are not those any more, or `join` refuses. After
    /// any other failure the domain stays unavailable, and a person looks again.
    pub(in crate::store) async fn settle<D: Settle>(
        &self,
        keep: Keep,
        accept: &str,
        with: &D::With,
    ) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        ensure!(
            matches!(&*place, Source::Lost(_) | Source::Unreadable { .. }),
            "nobody doubts where the {} are",
            D::NAME
        );
        let both = self.both_sides::<D>().await?.context(REPAIR)?;
        ensure!(
            both.accept()? == accept,
            "the {} have changed; look at them again",
            D::NAME
        );
        let (main, home) = (&both.main, both.home.as_ref().map(|home| &home.1));
        let rows = match keep {
            Keep::Main => D::join(main.clone(), home, with)?,
            Keep::Home => {
                let home = home.context("the ledger has no such rows")?;
                D::join(home.clone(), Some(main), with)?
            }
        };
        let ledger = D::place(self).opened();
        ensure!(
            both.home.is_none() || ledger.is_some(),
            "the ledger has these {} and is not open, so they cannot be removed there",
            D::NAME
        );
        let choice = json!({
            "keep": keep,
            "generation": both.home.as_ref().map(|home| &home.0),
            "accept": accept,
            "at_ms": chrono::Utc::now().timestamp_millis(),
        });
        self.note_choice::<D>(choice).await?;
        *place = match keep {
            Keep::Main => {
                self.settle_on_main(both, rows).await?;
                Source::Main
            }
            Keep::Home => Source::Home(self.settle_on_home(both, rows).await?),
        };
        tracing::warn!(domain = D::NAME, ?keep, "a person has settled a domain");
        Ok(())
    }

    /// First the main Store gets what the ledger protects, then the ledger loses its
    /// rows, and only then the main Store answers again.
    async fn settle_on_main<D: Settle>(&self, both: Both<D>, rows: D::Rows) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let mut tx = sql::immediate(&db.pool, "ledger_place::settle").await?;
        if rows != both.main {
            // The guards look at the mark. It is away inside this transaction only.
            let mark = sql::query(DROP_MARK).bind(MARKS).bind(D::NAME);
            mark.execute(&mut *tx).await?;
            D::change_main(&mut tx, &rows).await?;
        }
        let mark = sql::query(PUT_MARK).bind(MARKS).bind(D::NAME);
        mark.bind(UNREADABLE).execute(&mut *tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("before the settled rows")?;
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the settled rows")?;
        ensure!(
            D::read_main(self).await? == rows,
            "the settled {} differ",
            D::NAME
        );
        if let (Some((there, last)), Some(ledger)) = (both.home, D::place(self).opened()) {
            ledger
                .core::<D, _>(WriteClass::Control, move |tx| {
                    let same = generation(tx, D::NAME)? == there && D::read(tx)? == last;
                    ensure!(same, "the ledger has other {}", D::NAME);
                    D::clear(tx)
                })
                .await?;
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the ledger commit")?;
        }
        self.set_moved_mark::<D>(None).await
    }

    /// The ledger gets what the main Store protects. Then the main Store knows this
    /// ledger, and refuses changes of its own rows.
    async fn settle_on_home<D: Settle>(&self, both: Both<D>, rows: D::Rows) -> Result<Arc<Home>> {
        let (there, last) = both.home.context("the ledger has no such rows")?;
        let (path, ledger) = (D::place(self).looked(), D::place(self).opened());
        let path: PathBuf = path.context("no Home is configured")?;
        let ledger = ledger.context("the Home is not open")?;
        let (now, known) = (chrono::Utc::now().timestamp_millis(), there.clone());
        ledger
            .core::<D, _>(WriteClass::Control, move |tx| {
                let same = generation(tx, D::NAME)? == known && D::read(tx)? == last;
                ensure!(same, "the ledger has other {}", D::NAME);
                if rows != last {
                    D::clear(tx)?;
                    D::write(tx, &rows, now)?;
                    let moved = format!("UPDATE {} SET generation=?", moved_table(D::NAME));
                    tx.execute(&moved, [&known])?;
                    ensure!(D::read(tx)? == rows, "the settled {} differ", D::NAME);
                }
                deal_with_restores::<D>(tx)
            })
            .await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the ledger commit")?;
        self.note_found::<D>(&move_mark(MOVED, &there)).await?;
        Ok(Arc::new(Home {
            path,
            ledger: Arc::clone(&D::place(self).ledger),
            generation: Some(there),
        }))
    }
}
