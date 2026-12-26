//! The shared move proves an interrupted import. On return keep a receipt
//! on both sides, so a pre-import Main cannot pass for the returned one.
use super::access::Access;
use super::*;

pub(super) const RETURNED: &str = "usage-returned";

pub(super) async fn returned(ledger: &Ledger) -> Result<Option<String>> {
    let look = ledger.clone();
    tokio::task::spawn_blocking(move || {
        look.read(|db| {
            if ledger_place::says(db, "core_usage_witness")? != Some(true) {
                return Ok(None);
            }
            Ok(Some(db.query_row(
                "SELECT returned FROM core_usage_witness WHERE singleton=1",
                [],
                |r| r.get(0),
            )?))
        })
    })
    .await?
}

impl Store {
    pub(super) async fn machines_for_usage(&self, ledger: &Ledger) -> Result<()> {
        let look = ledger.clone();
        let generation = tokio::task::spawn_blocking(move || look.read(require_machines)).await??;
        ensure!(
            self.moved_mark::<MachineTables>().await?.as_deref()
                == Some(&format!("moved:{generation}")),
            "Machines must be in Home in the same generation"
        );
        Ok(())
    }

    /// Resolve both copies before opening any usage reader. No fallback on uncertainty.
    pub(super) async fn locate_usage(&self, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage requires SQLite")
        };
        *db.usage.write() = Access::Closed;

        let result = self.resolve_usage(home, ledger).await;
        if result.is_err() {
            self.close_domain::<Usage>("usage reader unavailable").await;
        }
        result
    }

    async fn resolve_usage(&self, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
        self.locate_domain::<Usage>(Some(home.to_owned())).await?;
        // Also retain the path and ledger for the shared choice on a lost domain.
        self.connect_domain::<Usage>(ledger).await?;
        let place = self.place_of::<Usage>().await;
        match place {
            DomainPlace::Home => self.machines_for_usage(ledger).await?,
            DomainPlace::Main => ensure!(
                returned(ledger).await? == self.mark(RETURNED).await?,
                "different usage return"
            ),
            _ => bail!("usage unavailable"),
        }
        self.open_usage_access(home, place).await?;
        Ok(place)
    }

    async fn open_usage_access(&self, home: &Path, place: DomainPlace) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage requires SQLite")
        };
        let access = if place == DomainPlace::Home {
            let mark = self.moved_mark::<Usage>().await?.context("no usage mark")?;
            let generation = mark.strip_prefix("moved:").context("invalid usage mark")?;
            let access = self
                .stay::<Usage>()
                .await?
                .home()
                .cloned()
                .context("usage outside Home")?;
            Access::open(home, access, generation.to_owned()).await?
        } else {
            Access::Main
        };
        *db.usage.write() = access;
        Ok(())
    }

    async fn remember_return(&self) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage requires SQLite")
        };
        // write_back drops the moved mark and puts moving in the transaction
        // that replaces all three tables. Remember that copy even after note_end.
        sql::query(&format!(
            "CREATE TRIGGER IF NOT EXISTS usage_returned
            AFTER DELETE ON agent_api_operations
            WHEN OLD.owner_user_id='{owner}' AND OLD.parent_session_id=''
              AND OLD.operation_id='usage' AND OLD.request_hash LIKE 'moved:%'
            BEGIN INSERT INTO agent_api_operations
                (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
                VALUES ('{owner}','','{RETURNED}',substr(OLD.request_hash,7),0)
                ON CONFLICT(owner_user_id,parent_session_id,operation_id)
                DO UPDATE SET request_hash=excluded.request_hash; END",
            owner = ledger_place::MARKS
        ))
        .execute(&db.pool)
        .await?;
        Ok(())
    }

    /// Reserved for the Controller at start, before serving requests.
    async fn move_usage(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        let writes = self.moved.writes();
        if self.locate_usage(home, ledger).await? == DomainPlace::Home {
            return Ok(());
        }
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage requires SQLite")
        };
        self.machines_for_usage(ledger).await?;
        ledger_place::may_move::<Usage>(floor, writes)?;
        self.remember_return().await?;
        *db.usage.write() = Access::Closed;
        let result = self.move_domain::<Usage>(home, ledger, floor, writes).await;
        self.locate_usage(home, ledger).await?;
        result
    }

    /// Return to Main at the same stopped boundary as the import.
    async fn return_usage(&self, home: &Path, ledger: &Ledger) -> Result<()> {
        if self.locate_usage(home, ledger).await? == DomainPlace::Main {
            return Ok(());
        }
        self.remember_return().await?;
        let returning = self.go_back::<Usage>().await?;
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("usage requires SQLite")
        };
        *db.usage.write() = Access::Closed;
        let result = self
            .return_together(
                vec![returning],
                ledger,
                Box::new(|db| {
                    ensure!(
                        db.execute(
                            "INSERT OR REPLACE INTO core_usage_witness
                        SELECT 1,generation FROM core_usage_moved WHERE singleton=1",
                            []
                        )? == 1,
                        "wrong usage generation"
                    );
                    Ok(())
                }),
            )
            .await;
        self.locate_usage(home, ledger).await?;
        result
    }
}

pub(super) const ASKED: &str = "usage.asked";

impl Store {
    pub async fn usage_place(&self) -> DomainPlace {
        self.place_of::<Usage>().await
    }

    pub async fn usage_asked(&self) -> Result<Option<DomainPlace>> {
        self.mark(ASKED)
            .await?
            .map(|text| Ok(serde_json::from_str(&text)?))
            .transpose()
    }

    /// Queue one attempt. A crash never causes a second attempt by itself.
    pub async fn ask_usage(&self, target: DomainPlace, floor: Option<&Path>) -> Result<()> {
        ensure!(
            matches!(target, DomainPlace::Main | DomainPlace::Home),
            "invalid usage target"
        );
        ensure!(
            self.moved.writes().contains(&Usage::FORMAT)
                && floor.is_some_and(|file| ledger_format::reader_floor(file) >= Usage::FORMAT),
            "rollback_release_unverified"
        );
        let place = self.usage_place().await;
        ensure!(
            matches!(place, DomainPlace::Main | DomainPlace::Home),
            "usage unavailable"
        );
        if target == DomainPlace::Home {
            let ledger = self.moved.usage.opened().context("missing usage Home")?;
            self.machines_for_usage(&ledger).await?;
        }
        if place == target {
            return self.set_mark(ASKED, None).await;
        }
        self.no_session_in_the_hub().await?;
        self.set_mark(ASKED, Some(&serde_json::to_string(&target)?))
            .await
    }

    /// Start with usage closed. Failure to prove its owner must not keep
    /// other domains down. A refused move keeps the proven reader.
    pub async fn start_usage(
        &self,
        home: Option<&Path>,
        ledger: Option<&Ledger>,
        floor: Option<&Path>,
    ) {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return;
        };
        *db.usage.write() = Access::Closed;
        let start = async {
            if ledger.is_none() {
                self.locate_domain::<Usage>(home.map(Path::to_owned))
                    .await?;
                ensure!(
                    self.usage_place().await == DomainPlace::Main,
                    "usage ledger unavailable"
                );
                ensure!(
                    home.is_none()
                        && self.moved_mark::<Usage>().await?.is_none()
                        && self.mark(RETURNED).await?.is_none(),
                    "missing usage Home"
                );

                *db.usage.write() = Access::Main;
                if self.mark(ASKED).await?.is_some() {
                    self.set_mark(ASKED, None).await?;
                }
                return Ok(());
            }
            self.try_usage(
                home.context("missing usage Home")?,
                ledger.context("missing usage ledger")?,
                floor,
            )
            .await
        };
        if let Err(error) = start.await {
            if db.usage_writer().is_err() && self.usage_place().await != DomainPlace::Lost {
                self.close_domain::<Usage>("cannot prove usage ownership")
                    .await;
            }
            tracing::error!(
                error = format!("{error:#}"),
                "usage did not start or move as requested"
            );
        }
    }

    async fn try_usage(&self, home: &Path, ledger: &Ledger, floor: Option<&Path>) -> Result<()> {
        self.locate_usage(home, ledger).await?;
        let Some(target) = self.usage_asked().await? else {
            return Ok(());
        };
        self.set_mark(ASKED, None).await?;
        let floor = floor.context("missing usage floor")?;
        ensure!(
            self.moved.writes().contains(&Usage::FORMAT)
                && ledger_format::reader_floor(floor) >= Usage::FORMAT,
            "rollback_release_unverified"
        );
        self.no_session_in_the_hub().await?;
        match target {
            DomainPlace::Home => self.move_usage(home, ledger, floor).await,
            DomainPlace::Main => self.return_usage(home, ledger).await,
            _ => bail!("invalid usage target"),
        }
    }
}
