//! A person says which side of one session is right.
//!
//! Like `ledger_place::settle`, for a session alone. The main Store has the mark of an open
//! choice before the ledger changes, so whatever breaks it off, the person chooses again.
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

use super::{
    CoreTx, DOUBT, HOME, Ledger, SessionDomain, Side, Store, There, WriteClass, choice, fence,
    forget, name, put, put_mark, read_mark, sql, step, there,
};
use crate::store::{
    ledger_place::{Keep, write_copy},
    session_presence::LOOK,
};

const TO_MAIN: &str = "Goes on with the rows of the main Store. What only the ledger has is \
     lost; `loses` names it. A file keeps both sides as they were.";
const TO_HOME: &str = "Goes on with the rows of the ledger. What only the main Store has is \
     lost; `loses` names it. A file keeps both sides as they were.";
const NO_LEDGER: &str = "The ledger has no rows of this session. If they ever moved there, \
     what came afterwards is lost. Look for that ledger first.";

/// Both sides of one session, as they are now.
pub(super) struct Both<Rows> {
    pub(super) mark: Option<String>,
    pub(super) main: Rows,
    pub(super) there: Option<There>,
    /// Only while the ledger has it.
    pub(super) home: Option<Rows>,
}

impl<Rows: serde::Serialize + Clone> Both<Rows> {
    /// One digest of everything, also of what `facts` leaves out.
    fn accept(&self, domain: &str, session: &str) -> Result<String> {
        let seen = (
            domain,
            session,
            &self.mark,
            &self.main,
            &self.there,
            &self.home,
        );
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(&seen)?))
    }

    pub(super) fn joined<D: SessionDomain<Rows = Rows>>(
        &self,
        keep: Keep,
        with: &D::With,
    ) -> Result<Rows> {
        match keep {
            Keep::Main => D::join(self.main.clone(), self.home.as_ref(), with),
            Keep::Home => {
                let home = self.home.clone().context("the ledger has no such rows")?;
                D::join(home, Some(&self.main), with)
            }
        }
    }

    fn shown<D: SessionDomain<Rows = Rows>>(
        &self,
        keep: Keep,
        text: &str,
        with: &D::With,
    ) -> Value {
        let own = match keep {
            Keep::Main => Some(&self.main),
            Keep::Home => self.home.as_ref(),
        };
        let sides: Vec<_> = [Some(&self.main), self.home.as_ref()]
            .into_iter()
            .flatten()
            .collect();
        let mut shown = json!({"rows": own.map(D::facts), "text": text});
        match self.joined::<D>(keep, with) {
            Ok(joined) => shown["loses"] = D::loses(&joined, &sides),
            Err(error) => shown["refused"] = format!("{error:#}").into(),
        }
        shown
    }
}

/// Refuses other rows than a person has seen.
fn still<D: SessionDomain>(
    tx: &CoreTx<'_, D>,
    session: &str,
    seen: Option<&There>,
    rows: Option<&D::Rows>,
) -> Result<()> {
    let mut same = there(tx, D::NAME, session)?.as_ref() == seen;
    if let Some(rows) = rows {
        same = same && D::read(tx, session)? == *rows;
    }
    ensure!(same, "the ledger has other {}", D::NAME);
    Ok(())
}

impl Store {
    pub(super) async fn both_rows<D: SessionDomain>(&self, session: &str) -> Result<Both<D::Rows>> {
        let (ledger, pool) = self.by_session::<D>()?;
        let (look, of): (Ledger, _) = (ledger.clone(), session.to_owned());
        let read = move || {
            look.read(|db| {
                let tx = db.unchecked_transaction()?;
                let there = there(&tx, D::NAME, &of)?;
                let has = there.as_ref().is_some_and(|there| there.step == HOME);
                Ok((there, has.then(|| D::read(&tx, &of)).transpose()?))
            })
        };
        let (there, home) = spawn_blocking(read).await??;
        let mut db = sql::acquire(pool).await?;
        Ok(Both {
            mark: read_mark(&mut db, &name::<D>(session)).await?,
            main: D::read_main(&mut db, session).await?,
            there,
            home,
        })
    }

    /// What a person has to choose from for this session, `None` if it is not in doubt.
    /// `accept` stands for exactly these rows.
    ///
    /// # Errors
    /// When one of the stores cannot be read.
    pub(in crate::store) async fn session_doubt<D: SessionDomain>(
        &self,
        session: &str,
        with: &D::With,
    ) -> Result<Option<Value>> {
        let _turn = self.moved.by_session.turn.read().await;
        let (_, pool) = self.by_session::<D>()?;
        let found: (bool, bool) = sql::query_as(LOOK).bind(session).fetch_one(pool).await?;
        if found != (true, false) {
            // A purge needs no choice.
            return Ok(None);
        }
        let (_, _, Side::Doubt(reason)) = self.both_marks::<D>(session, true).await? else {
            return Ok(None);
        };
        let both = self.both_rows::<D>(session).await?;
        let last = read_mark(&mut *sql::acquire(pool).await?, &choice::<D>(session)).await?;
        let last: Option<Value> = last.map(|last| serde_json::from_str(&last)).transpose()?;
        let text = if both.home.is_some() {
            TO_MAIN
        } else {
            NO_LEDGER
        };
        let mut shown = json!({
            "reason": reason,
            "accept": both.accept(D::NAME, session)?,
            "after": D::AFTER,
            // One that broke off, if the session is still in doubt because of it.
            "last_choice": last,
            "main": both.shown::<D>(Keep::Main, text, with),
        });
        if both.home.is_some() {
            shown["home"] = both.shown::<D>(Keep::Home, TO_HOME, with);
        }
        Ok(Some(shown))
    }

    /// Go on with one side of this session. `accept` is what `session_doubt` said, so
    /// nobody chooses without having seen it. Sends and starts nothing.
    ///
    /// # Errors
    /// When the session is not in doubt, the rows are not those any more, or `join`
    /// refuses. After any other failure it stays in doubt, and a person looks again.
    pub(in crate::store) async fn choose_session<D: SessionDomain>(
        &self,
        session: &str,
        keep: Keep,
        accept: &str,
        with: &D::With,
    ) -> Result<()> {
        let _turn = self.moved.by_session.turn.write().await;
        let (ledger, pool) = self.by_session::<D>()?;
        let found: (bool, bool) = sql::query_as(LOOK).bind(session).fetch_one(pool).await?;
        ensure!(
            found == (true, false),
            "the session is not here, so its purge ends by itself"
        );
        let (_, _, Side::Doubt(_)) = self.both_marks::<D>(session, true).await? else {
            bail!("nobody doubts where the {} of this session are", D::NAME)
        };
        let both = self.both_rows::<D>(session).await?;
        ensure!(
            both.accept(D::NAME, session)? == accept,
            "the {} have changed; look at them again",
            D::NAME
        );
        let rows = both.joined::<D>(keep, with)?;
        let record = self.keep_both::<D>(session, keep, accept, &both).await?;
        let mut tx = sql::immediate(pool, "by_session::settle").await?;
        fence::<D>(&mut tx).await?;
        put_mark(&mut tx, &choice::<D>(session), Some(&record.to_string())).await?;
        if keep == Keep::Main && rows != both.main {
            // The fence looks at the mark. It is away inside this transaction only.
            put_mark(&mut tx, &name::<D>(session), None).await?;
            D::write_main(&mut tx, session, &rows).await?;
            let same = D::read_main(&mut tx, session).await? == rows;
            ensure!(same, "the settled {} differ", D::NAME);
        }
        put_mark(&mut tx, &name::<D>(session), Some(DOUBT)).await?;
        step("before the choice is noted")?;
        sql::commit(tx).await?;
        step("after the choice is noted")?;
        let known = both.there.as_ref().map(|there| there.generation.clone());
        let of = session.to_owned();
        let end = move |tx: &CoreTx<'_, D>| {
            still::<D>(tx, &of, both.there.as_ref(), both.home.as_ref())?;
            let Some(there) = both.there.filter(|_| keep == Keep::Home) else {
                return forget(tx, &of);
            };
            if Some(&rows) != both.home.as_ref() {
                D::clear(tx, &of)?;
                D::write(tx, &of, &rows)?;
                ensure!(D::read(tx, &of)? == rows, "the settled {} differ", D::NAME);
            }
            // Somebody has dealt with the restores until now.
            put(tx, &of, HOME, &there.generation)
        };
        ledger.core(WriteClass::Control, end).await?;
        step("after the ledger commit")?;
        let mark = known.filter(|_| keep == Keep::Home);
        let mark = mark.map(|generation| format!("{HOME}:{generation}"));
        self.change_mark::<D>(session, mark.as_deref()).await?;
        tracing::warn!(domain = D::NAME, ?keep, "a person has settled a session");
        Ok(())
    }

    /// The file with both sides, and the record of the choice.
    async fn keep_both<D: SessionDomain>(
        &self,
        session: &str,
        keep: Keep,
        accept: &str,
        both: &Both<D::Rows>,
    ) -> Result<Value> {
        let mut record = json!({
            "keep": keep,
            "generation": both.there.as_ref().map(|there| &there.generation),
            "accept": accept,
            "at_ms": chrono::Utc::now().timestamp_millis(),
        });
        // Without rows in a ledger nothing is dropped.
        if let Some((rows, home)) = both.home.as_ref().zip(self.moved.directory.get()) {
            let mut copy = record.clone();
            copy["domain"] = D::NAME.into();
            copy["session"] = session.into();
            copy["main"] = D::copy(&both.main)?;
            copy["home"] = D::copy(rows)?;
            let home = home.clone();
            let write = move || write_copy(&home, D::NAME, copy);
            let path = spawn_blocking(write)
                .await?
                .context("keep a copy of both sides")?;
            record["both_sides"] = path.display().to_string().into();
        }
        Ok(record)
    }
}
