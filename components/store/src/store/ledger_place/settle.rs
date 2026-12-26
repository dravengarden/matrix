//! A person says which store is right, after nobody could tell where a domain is.
//!
//! The main Store and the ledger are then from different times, or the ledger is gone.
//! The domain stays unavailable until somebody has seen what each choice loses and has
//! chosen. Whatever is chosen, what protects an account or a Machine is kept from both
//! sides. A crash at any point leaves the domain unavailable, or settled.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    fn join(kept: Self::Rows, other: Option<&Self::Rows>, with: &Self::With) -> Result<Self::Rows>;
    /// What a person has to know about the rows of one side, without a secret. A choice
    /// is refused if this has changed.
    fn facts(rows: &Self::Rows) -> Value;
    /// What is gone from `other` once `kept` goes on.
    fn loses(kept: &Self::Rows, other: &Self::Rows) -> Value;
    /// Give the main Store these rows. They are its own ones, changed and added to.
    fn change_main(
        db: &mut sqlx::SqliteConnection,
        rows: &Self::Rows,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Remove every row, and the one in `core_<NAME>_moved`.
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

    /// Go on with one side. `accept` is what `doubt` said, so nobody chooses without
    /// having seen it.
    ///
    /// # Errors
    /// When nothing is in doubt or the rows are not those any more. After any other
    /// failure the domain stays unavailable, and a person looks again.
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
        *place = match keep {
            Keep::Main => {
                self.settle_on_main::<D>(both, with).await?;
                Source::Main
            }
            Keep::Home => Source::Home(self.settle_on_home::<D>(both, with).await?),
        };
        tracing::warn!(domain = D::NAME, ?keep, "a person has settled a domain");
        Ok(())
    }

    /// First the main Store gets what the ledger protects, then the ledger loses its
    /// rows, and only then the main Store answers again.
    async fn settle_on_main<D: Settle>(&self, both: Both<D>, with: &D::With) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let ledger = D::place(self).opened();
        ensure!(
            both.home.is_none() || ledger.is_some(),
            "the ledger has these {} and is not open, so they cannot be removed there",
            D::NAME
        );
        let rows = D::join(both.main, both.home.as_ref().map(|home| &home.1), with)?;
        let mut tx = sql::immediate(&db.pool, "ledger_place::settle").await?;
        // The guards look at the mark. It is away inside this transaction only.
        let mark = sql::query(DROP_MARK).bind(MARKS).bind(D::NAME);
        mark.execute(&mut *tx).await?;
        D::change_main(&mut tx, &rows).await?;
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
        if let (Some((there, last)), Some(ledger)) = (both.home, ledger) {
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
    async fn settle_on_home<D: Settle>(&self, both: Both<D>, with: &D::With) -> Result<Arc<Home>> {
        let (there, last) = both.home.context("the ledger has no such rows")?;
        let (path, ledger) = (D::place(self).looked(), D::place(self).opened());
        let path: PathBuf = path.context("no Home is configured")?;
        let ledger = ledger.context("the Home is not open")?;
        let rows = D::join(last.clone(), Some(&both.main), with)?;
        let (now, known) = (chrono::Utc::now().timestamp_millis(), there.clone());
        ledger
            .core::<D, _>(WriteClass::Control, move |tx| {
                let same = generation(tx, D::NAME)? == known && D::read(tx)? == last;
                ensure!(same, "the ledger has other {}", D::NAME);
                D::clear(tx)?;
                D::write(tx, &rows, now)?;
                deal_with_restores::<D>(tx)?;
                let moved = format!("UPDATE {} SET generation=?", moved_table(D::NAME));
                tx.execute(&moved, [&known])?;
                ensure!(D::read(tx)? == rows, "the settled {} differ", D::NAME);
                Ok(())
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
