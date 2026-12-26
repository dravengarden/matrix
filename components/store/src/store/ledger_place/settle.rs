//! A person says which store is right, after nobody could tell where a domain is.
//!
//! The main Store and the ledger are then from different times, or the ledger is gone.
//! The domain stays unavailable until somebody has seen what each choice loses and has
//! chosen. Whatever is chosen, what protects an account or a Machine is kept from both
//! sides. A crash at any point leaves the domain unavailable, or settled. The main Store
//! notes each choice before anything changes, with the generation of the ledger's rows,
//! and has the mark of a doubt before the ledger changes.
//! `model_tests.rs` has a small domain with all of it.
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    Arc, DROP_MARK, Domain, Home, MARKS, MOVED, PUT_MARK, Source, StorageBackend, Store,
    UNREADABLE, copies::write_copy, deal_with_restores, generation, has, is_copy, move_mark,
    moved_table, open_read_only, sql,
};
use crate::{
    actor_ledger::{CoreTx, WriteClass},
    file_origin,
};

/// Which rows go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    Main,
    Home,
}

// The final admission proof also spans Main and Home, but lives outside
// the ordinary domain routing table. Share the review and decision protocol.
pub(crate) fn present_choice(
    shown: &mut Value,
    accept: String,
    after: &str,
    main: Value,
    home: Value,
) {
    shown["accept"] = accept.into();
    shown["after"] = after.into();
    shown["main"] = main;
    shown["home"] = home;
}

pub(crate) fn confirm_choice(
    domain: &str,
    keep: Keep,
    generation: Option<&str>,
    expected: &str,
    accept: &str,
) -> Result<Value> {
    ensure!(
        expected == accept,
        "the {domain} have changed; look at them again"
    );
    Ok(json!({
        "keep": keep,
        "generation": generation,
        "accept": accept,
        "at_ms": chrono::Utc::now().timestamp_millis(),
    }))
}

const REPAIR: &str = "The ledger file cannot be read, so nobody can choose yet. Repair or \
     restore it. If it is lost for good, put it aside, restart, and look again.";
const NO_LEDGER: &str = "The ledger that this Controller finds has no such rows. If they ever \
     moved into a ledger, everything that was written there since is lost. Look for that \
     ledger first.";
const TO_MAIN: &str = "Goes on with the rows of the main Store. What only the ledger has is \
     lost; `loses` names it. A file keeps the permitted evidence from each side.";
const TO_HOME: &str = "Goes on with the rows of the ledger. What only the main Store has is \
     lost; `loses` names it. A file keeps the permitted evidence from each side.";

/// A domain with a choice between both stores. A choice is refused if anything in the rows
/// has changed since a person has seen them.
pub(in crate::store) trait Settle: Domain<Rows: serde::Serialize> {
    /// What `join` has to know besides the rows.
    type With: Send + Sync;

    /// What holds after either choice, for the person who chooses.
    const AFTER: &'static str;

    /// Include any Main evidence needed to decide which Home rows can return.
    /// It participates in the same acceptance digest as the rows.
    fn read_main_for_choice(
        store: &Store,
        _home: Option<&Self::Rows>,
    ) -> impl Future<Output = Result<Self::Rows>> + Send {
        Self::read_main(store)
    }

    /// The `kept` rows, with all that protects from the `other` ones, if there are any.
    /// Both sides can have different rows of the same ID: the kept one goes on.
    ///
    /// An error refuses the choice, and nothing has changed. That is right while work goes
    /// on that `With` shows and that ends by itself. It is never the answer to what the
    /// rows say, for example that something in them has begun: nothing can end it while
    /// the domain is in doubt, and so nobody could ever choose. It goes on as uncertain.
    /// Call `choice_tests::a_choice_always_works` for each domain.
    fn join(kept: Self::Rows, other: Option<&Self::Rows>, with: &Self::With) -> Result<Self::Rows>;
    /// What a person has to know about the rows of one side, without a secret.
    fn facts(rows: &Self::Rows) -> Value;
    /// What was in one of the `sides` and is not in the rows that `join` made of them,
    /// also if it is replaced there.
    fn loses(joined: &Self::Rows, sides: &[&Self::Rows]) -> Value;
    /// What a person can still read of both sides after the choice, in a file beside the
    /// ledger. It has to be complete, also what the rows only refer to, but it has no
    /// secret, no key, no token and no digest of one: then it is `facts`.
    /// Rows of a session without its ID have to be inside the row that names it, or its
    /// purge does not find them there.
    fn copy(rows: &Self::Rows) -> Result<Value> {
        Ok(serde_json::to_value(rows)?)
    }
    /// Domains with external objects can publish the manifest and files together.
    fn save_copy(
        home: &Path,
        copy: Value,
        _main: &Self::Rows,
        _there: &Self::Rows,
    ) -> Result<PathBuf> {
        write_copy(home, Self::NAME, copy)
    }

    /// Give the main Store these rows. They are its own ones, changed and added to. Not
    /// called if `join` has left them as they were.
    fn change_main(
        db: &mut sqlx::SqliteConnection,
        rows: &Self::Rows,
    ) -> impl Future<Output = Result<()>> + Send;
    /// Remove every row, and the one in `core_<NAME>_moved`, with all that the ledger
    /// still wanted to do for them.
    fn clear(tx: &CoreTx<'_, Self>) -> Result<()>;
    /// Restore any Main tables needed by Home writers before publishing Home.
    fn prepare_home(_store: &Store) -> impl Future<Output = Result<()>> + Send {
        std::future::ready(Ok(()))
    }
    /// What this process has to know besides, before anybody can use the rows again.
    fn settled(_store: &Store, _keep: Keep) {}
}

/// What the ledger has.
#[derive(PartialEq, serde::Serialize)]
pub(super) struct There<Rows> {
    /// Of the move that brought them.
    generation: String,
    /// The last restore of the file, and whether it is one that nobody has dealt with.
    /// Only for a domain that is in doubt after one.
    restored: Option<(Option<i64>, bool)>,
    pub(super) rows: Rows,
}

/// Both sides, as they are now.
struct Both<D: Domain> {
    mark: Option<String>,
    main: D::Rows,
    home: Option<There<D::Rows>>,
}

impl<D: Settle> Both<D> {
    /// One digest of everything, also of what `facts` leaves out. It shows no secret, and
    /// not the digest of one.
    fn accept(&self) -> Result<String> {
        let seen = serde_json::to_vec(&(D::NAME, &self.mark, &self.main, &self.home))?;
        Ok(crate::digest::hex_sha256(&seen))
    }

    /// The rows that go on.
    fn joined(&self, keep: Keep, with: &D::With) -> Result<D::Rows> {
        let home = self.home.as_ref().map(|home| &home.rows);
        match keep {
            Keep::Main => D::join(self.main.clone(), home, with),
            Keep::Home => {
                let home = home.context("the ledger has no such rows")?;
                D::join(home.clone(), Some(&self.main), with)
            }
        }
    }

    /// What a person sees of one side.
    fn shown(&self, keep: Keep, text: &str, with: &D::With) -> Value {
        let home = self.home.as_ref().map(|home| &home.rows);
        let own = match keep {
            Keep::Main => Some(&self.main),
            Keep::Home => home,
        };
        let sides: Vec<_> = [Some(&self.main), home].into_iter().flatten().collect();
        let mut shown = json!({"rows": own.map(D::facts), "text": text});
        match self.joined(keep, with) {
            Ok(joined) => shown["loses"] = D::loses(&joined, &sides),
            Err(error) => shown["refused"] = format!("{error:#}").into(),
        }
        shown
    }
}

/// The key in `settings` of the last choice. The name of the domain follows.
const CHOICE: &str = "home_domain_choice:";

/// Call it in a transaction. `home` is the directory of the file.
pub(super) fn in_ledger<D: Domain>(tx: &Connection, home: &Path) -> Result<Option<There<D::Rows>>> {
    if !has::<D>(tx)? {
        return Ok(None);
    }
    let restored = if D::COPY_IN_DOUBT {
        Some((file_origin::recorded_restore(tx)?, is_copy::<D>(tx, home)?))
    } else {
        None
    };
    Ok(Some(There {
        generation: generation(tx, D::NAME)?,
        restored,
        rows: D::read(tx)?,
    }))
}

/// Refuses other rows than a person has seen.
fn still<D: Domain>(tx: &CoreTx<'_, D>, home: &Path, last: &There<D::Rows>) -> Result<()> {
    let same = in_ledger::<D>(tx, home)?.as_ref() == Some(last);
    ensure!(same, "the ledger has other {}", D::NAME);
    Ok(())
}

impl Store {
    /// `Err` inside if the ledger cannot be read.
    async fn both_sides<D: Settle>(&self) -> Result<Result<Both<D>>> {
        let (home, ledger) = (D::place(self).looked(), D::place(self).opened());
        let there = spawn_blocking(move || {
            let Some(home) = home else {
                return Ok(None);
            };
            let read = |db: &Connection| in_ledger::<D>(&*db.unchecked_transaction()?, &home);
            match ledger {
                Some(ledger) => ledger.read(read),
                None => open_read_only(&home)?.map_or(Ok(None), |db| read(&db)),
            }
        });
        let home = match there.await? {
            Ok(home) => home,
            Err(error) => return Ok(Err(error)),
        };
        Ok(Ok(Both {
            mark: self.moved_mark::<D>().await?,
            main: D::read_main_for_choice(self, home.as_ref().map(|side| &side.rows)).await?,
            home,
        }))
    }

    /// The rows of the ledger, also of one that is in doubt. `None` if it has none, or
    /// cannot be read.
    pub(in crate::store) async fn rows_in_ledger<D: Settle>(&self) -> Result<Option<D::Rows>> {
        let both = self.both_sides::<D>().await?.ok();
        Ok(both.and_then(|both| both.home).map(|home| home.rows))
    }

    /// What a person has to choose from, `None` while there is nothing to choose.
    /// `accept` stands for exactly these rows. Works without an open Home.
    pub(in crate::store) async fn doubt<D: Settle>(&self, with: &D::With) -> Result<Option<Value>> {
        // A ledger that can be read again may answer without a choice.
        if self.is_available::<D>().await {
            return Ok(None);
        }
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
        let (text, home) = if both.home.is_some() {
            (TO_MAIN, both.shown(Keep::Home, TO_HOME, with))
        } else {
            (NO_LEDGER, Value::Null)
        };
        present_choice(
            &mut shown,
            both.accept()?,
            D::AFTER,
            both.shown(Keep::Main, text, with),
            home,
        );
        Ok(Some(shown))
    }

    /// What a person has chosen last: the side, the generation of the ledger's rows,
    /// `accept`, the time, and in `both_sides` the file with the rows from before. It says
    /// nothing about whether the choice was completed.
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
        let mut choice = confirm_choice(
            D::NAME,
            keep,
            both.home.as_ref().map(|home| home.generation.as_str()),
            &both.accept()?,
            accept,
        )?;
        let rows = both.joined(keep, with)?;
        let ledger = D::place(self).opened();
        ensure!(
            both.home.is_none() || ledger.is_some(),
            "the ledger has these {} and is not open, so they cannot be removed there",
            D::NAME
        );
        // Without rows in a ledger nothing is dropped.
        let both = if let Some(home) = D::place(self).looked().filter(|_| both.home.is_some()) {
            let mut copy = choice.clone();
            copy["domain"] = D::NAME.into();
            let write = spawn_blocking(move || -> Result<_> {
                let other = &both.home.as_ref().context("missing ledger rows")?.rows;
                copy["main"] = D::copy(&both.main)?;
                copy["home"] = D::copy(other)?;
                let path = D::save_copy(&home, copy, &both.main, other)?;
                Ok((path, both))
            });
            let (path, both) = write.await?.context("keep a copy of both sides")?;
            #[cfg(test)]
            faults::hit("after the evidence is durable")?;
            #[cfg(test)]
            faults::hit("after the private choice copy")?;
            choice["both_sides"] = path.display().to_string().into();
            both
        } else {
            both
        };
        self.note_choice::<D>(choice).await?;
        let settled = match keep {
            Keep::Main => {
                self.settle_on_main(both, rows).await?;
                Source::Main
            }
            Keep::Home => Source::Home(self.settle_on_home(both, rows).await?),
        };
        #[cfg(test)]
        faults::hit("after the final choice mark")?;
        D::settled(self, keep);
        *place = settled;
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
        if let (Some(last), Some(ledger)) = (both.home, D::place(self).opened()) {
            let home = D::place(self).looked().context("no Home is configured")?;
            ledger
                .core::<D, _>(WriteClass::Control, move |tx| {
                    still(tx, &home, &last)?;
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
        let last = both.home.context("the ledger has no such rows")?;
        let (path, ledger) = (D::place(self).looked(), D::place(self).opened());
        let path: PathBuf = path.context("no Home is configured")?;
        let ledger = ledger.context("the Home is not open")?;
        D::prepare_home(self).await?;
        // After an older copy of the same move the mark still fits, and would open the
        // domain once the ledger has dealt with the restore.
        if both.mark.as_deref() != Some(UNREADABLE) {
            self.note_found::<D>(UNREADABLE).await?;
        }
        #[cfg(test)]
        faults::hit("before the chosen ledger rows")?;
        let now = chrono::Utc::now().timestamp_millis();
        let (there, known) = (last.generation.clone(), last.generation.clone());
        let home = path.clone();
        ledger
            .core::<D, _>(WriteClass::Control, move |tx| {
                still(tx, &home, &last)?;
                if rows != last.rows {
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
