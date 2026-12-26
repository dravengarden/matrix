//! Return a fenced collection from the Home held by its place. The ledger
//! remains authoritative through the Main commit. Only clearing it decides.
use super::*;
use serde_json::json;

pub(in crate::store) trait ConnectedReturn: Settle {
    fn allowed(_db: &Connection) -> Result<()> {
        Ok(())
    }

    /// Reconcile under the exclusive place before publishing anything in Main.
    fn returning(_main: &Self::Rows, home: Self::Rows) -> Result<Self::Rows> {
        Ok(home)
    }

    fn strengthen(_tx: &CoreTx<'_, Self>, _rows: &Self::Rows) -> Result<()> {
        bail!("unexpected change to the ledger rows")
    }

    fn collect(db: &mut sqlx::SqliteConnection) -> impl Future<Output = Result<Self::Rows>> + Send;
    fn replace(
        db: &mut sqlx::SqliteConnection,
        rows: &Self::Rows,
    ) -> impl Future<Output = Result<()>> + Send;
}

fn verify<D: ConnectedReturn>(db: &Connection, path: &Path, generation: &str) -> Result<()> {
    check::<D>(db, Some(generation))?;
    ensure!(!is_copy::<D>(db, path)?, "{OLDER_COPY}");
    ensure!(has_begun(db, D::NAME, generation)?, "{ANOTHER_MOVE}");
    D::allowed(db)
}

impl Store {
    pub(in crate::store) async fn return_connected<D: ConnectedReturn>(&self) -> Result<()> {
        let mut place = D::place(self).source.write().await;
        let Source::Home(home) = &*place else {
            bail!("{} are not in Home", D::NAME)
        };
        let ledger = home
            .ledger
            .get()
            .context("connect the Home before return")?
            .clone();
        let generation = home
            .generation
            .clone()
            .filter(|g| !g.is_empty())
            .context(ANOTHER_MOVE)?;
        let path = home.path.clone();
        let expected = move_mark(MOVED, &generation);
        ensure!(
            self.moved_mark::<D>().await?.as_deref() == Some(&expected),
            "{ANOTHER_MOVE}"
        );
        self.fence::<D>().await?;
        let directory = path.clone();
        let witness = generation.clone();
        let rows = home
            .read::<D, _>(move |db| {
                verify::<D>(db, &directory, &witness)?;
                D::read(db)
            })
            .await?;
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("return requires SQLite")
        };
        let mut tx = sql::immediate(&db.pool, "ledger_place::return_connected").await?;
        let main = D::collect(&mut tx).await?;
        let directory = path.clone();
        let copy = json!({"domain":D::NAME,"generation":generation,
            "at_ms":chrono::Utc::now().timestamp_millis(),"main":D::copy(&main)?, "home":D::copy(&rows)?});
        spawn_blocking(move || write_copy(&directory, D::NAME, copy)).await??;
        #[cfg(test)]
        faults::hit("return copy saved")?;
        let next = D::returning(&main, rows.clone())?;

        // After interruption nobody in this process may fall through to Main.
        *place = Source::Lost(NOT_NOTED.into());
        if next != rows {
            let (directory, witness, updated) = (path.clone(), generation.clone(), next.clone());
            ledger
                .core::<D, _>(WriteClass::Control, move |db| {
                    verify::<D>(db, &directory, &witness)?;
                    ensure!(D::read(db)? == rows, "changed before return");
                    D::strengthen(db, &updated)?;
                    ensure!(D::read(db)? == updated, "incomplete ledger change");
                    Ok(())
                })
                .await?;
            #[cfg(test)]
            faults::hit("return protection committed")?;
        }
        let remove = format!("{DROP_MARK} AND request_hash=$3");
        let changed = sql::query(&remove)
            .bind(MARKS)
            .bind(D::NAME)
            .bind(expected)
            .execute(&mut *tx)
            .await?;
        ensure!(changed.rows_affected() == 1, "the move mark changed");
        #[cfg(test)]
        faults::hit("return mark removed")?;
        D::replace(&mut tx, &next).await?;
        ensure!(D::collect(&mut tx).await? == next, "incomplete return");
        sql::query(PUT_MARK)
            .bind(MARKS)
            .bind(D::NAME)
            .bind(move_mark(MOVING, &generation))
            .execute(&mut *tx)
            .await?;
        #[cfg(test)]
        faults::hit("return rows fenced")?;
        sql::commit(tx).await?;
        #[cfg(test)]
        faults::hit("after the main commit")?;
        ledger
            .core::<D, _>(WriteClass::Control, move |db| {
                verify::<D>(db, &path, &generation)?;
                ensure!(D::read(db)? == next, "changed during return");
                D::clear(db)?;
                #[cfg(test)]
                faults::hit("return ledger cleared")?;
                Ok(())
            })
            .await?;
        #[cfg(test)]
        faults::hit("after the ledger commit")?;
        self.note_end(&[D::NAME], None).await?;
        *place = Source::Main;
        Ok(())
    }
}
