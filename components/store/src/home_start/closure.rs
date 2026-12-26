//! Offline, before any work can run. Publish last and withdraw first.
//! A crash between files denies admission until the same operation finishes.
use super::*;

pub(super) fn boundary(_point: &str) -> Result<()> {
    #[cfg(test)]
    crate::store::preferences::faults::hit(_point)?;
    Ok(())
}

impl Home<'_> {
    /// Record the compared moves. The caller retains the same operation ID
    /// across retries. The host has already pinned a capable rollback reader.
    ///
    /// # Errors
    /// Refuses a non-writer release, missing evidence or a different closure.
    pub fn seal(
        &self,
        writer: &mut HomeWriter,
        recorded_epoch: i64,
        generation: &str,
        compared: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.seal_as(
            writer,
            recorded_epoch,
            generation,
            compared,
            ledger_format::WRITES,
        )
    }

    pub(super) fn seal_as(
        &self,
        writer: &mut HomeWriter,
        recorded_epoch: i64,
        generation: &str,
        compared: &BTreeMap<String, String>,
        writes: &[u32],
    ) -> Result<()> {
        let floor = ledger_format::reader_floor(self.floor);
        ensure!(
            writes.contains(&HOME_START) && floor >= HOME_START,
            "reader floor not established"
        );
        let prior = self.pin()?;
        writer.install_core::<Proof>()?;
        boundary("proof installed")?;
        let pin = writer.core::<Proof, _>(|tx| {
            self.check_writer(tx)?;
            let epoch = epoch(tx)?;
            ensure!(
                &generations(tx, self.domains, &Marks::Compare)? == compared,
                "moves changed after comparison"
            );
            let moves = generations(tx, self.domains, &Marks::Seal)?;
            let files = files(self.dir, self.auth, tx)?;
            let main = database(self.main)?;
            let main = main.unchecked_transaction()?;
            crate::file_origin::start_witness::verify_main(self.dir, &main, &files.main)?;
            let actors = owners(tx)?;
            let (sessions, remaining) =
                crate::store::session_marks::closure_sessions(&main, &actors)?;
            let remaining = remaining.len();
            ensure!(
                remaining == 0,
                "Sessions still in Main or without a matching actor ({remaining})"
            );
            ensure!(actors == sessions, "Main and Home disagree on sessions");
            let new = Record {
                previous_pin: prior
                    .as_ref()
                    .filter(|p| p.withdrawn)
                    .map(|p| p.digest.clone()),
                sessions,
                home: self.id.into(),
                generation: generation.into(),
                minimum: floor,
                epoch,
                moves: moves.clone(),
                files: files.clone(),
            };
            let current = record(tx)?;
            let saved = match &current {
                Some((old, false)) => {
                    ensure!(old.generation == generation, "another closure is active");
                    old
                }
                Some((old, true)) => {
                    let mut retired = Pin::of(old)?;
                    retired.withdrawn = true;
                    ensure!(
                        prior.as_ref() == Some(&retired) && old.generation != generation,
                        "wrong returned generation"
                    );
                    &new
                }
                None => {
                    if let Some(prior) = &prior {
                        ensure!(
                            prior.withdrawn && retire::permits(tx, &prior.digest, &new)?,
                            "missing previous closure"
                        );
                    }
                    &new
                }
            };
            let pin = Pin::of(saved)?;
            ensure!(
                !prior.as_ref().is_some_and(
                    |old| old.withdrawn && saved.previous_pin.as_ref() != Some(&old.digest)
                ),
                "withdrawal in progress"
            );
            if let Some(old) = &prior
                && !old.withdrawn
            {
                ensure!(old == &pin, "different closure pin");
            }
            ledger_format::mark_as(tx, self.floor, HOME_START, writes)?;
            let evidence = Evidence {
                record: saved.clone(),
                sessions_match: saved.sessions == new.sessions,
                pinned: true,
                floor,
                reader: floor,
                ledger_reader: ledger_format::required_reader(tx)?.context("no ledger floor")?,
                epoch,
                recorded_epoch,
                files,
                moved: moves,
            };
            ensure!(
                matches!(
                    rules::decide(self.id, false, false, Some(&evidence)),
                    Decision::Open(_)
                ),
                "incomplete closure"
            );
            if current.is_none_or(|(_, withdrawn)| withdrawn) {
                tx.execute(
                    "INSERT INTO core_start_proof VALUES(1,?1,?2,0)
                    ON CONFLICT(singleton) DO UPDATE SET record=excluded.record,
                    handled=excluded.handled,withdrawn=0",
                    (
                        serde_json::to_string(&new)?,
                        serde_json::to_string(&Epochs::default())?,
                    ),
                )?;
            }
            boundary("before proof commit")?;
            Ok(pin)
        })?;
        boundary("after proof commit")?;
        pin.publish(self.dir)?;
        boundary("proof published")
    }

    pub(super) fn check_writer(&self, db: &Connection) -> Result<()> {
        let path: String = db.query_row(
            "SELECT file FROM pragma_database_list WHERE name='main'",
            [],
            |row| row.get(0),
        )?;
        ensure!(
            Path::new(&path).canonicalize()? == self.dir.join("home.sqlite3").canonicalize()?,
            "wrong Home writer"
        );
        Ok(())
    }

    /// Revoke admission before the supported inverse moves. Never lowers
    /// the floor or writes an old main Store.
    ///
    /// # Errors
    /// Refuses to withdraw another generation or a mismatched pin.
    pub fn withdraw(&self, writer: &mut HomeWriter, generation: &str) -> Result<()> {
        self.withdraw_as(writer, generation, ledger_format::WRITES)
    }

    pub(super) fn withdraw_as(
        &self,
        writer: &mut HomeWriter,
        generation: &str,
        writes: &[u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&HOME_START) && ledger_format::reader_floor(self.floor) >= HOME_START,
            "reader floor not established"
        );
        let mut pin = self.pin()?.context("missing pin")?;
        writer.core::<Proof, _>(|tx| {
            self.check_writer(tx)?;
            let (saved, withdrawn) = record(tx)?.context("missing closure")?;
            ensure!(
                saved.home == self.id
                    && saved.generation == generation
                    && Pin::of(&saved)?.digest == pin.digest
                    && (!withdrawn || pin.withdrawn),
                "wrong closure"
            );
            Ok(())
        })?;
        boundary("before withdrawing pin")?;
        pin.withdrawn = true;
        pin.publish(self.dir)?;
        boundary("after withdrawing pin")?;
        writer.core::<Proof, _>(|tx| {
            ensure!(
                tx.execute(
                    "UPDATE core_start_proof SET withdrawn=1 WHERE singleton=1",
                    []
                )? == 1,
                "missing proof"
            );
            boundary("before withdrawal commit")
        })?;
        boundary("after withdrawal commit")
    }
}
