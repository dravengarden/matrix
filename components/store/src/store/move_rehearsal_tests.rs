//! Workers for components/store/tests/move-rehearsal. Only the parent knows the source backup.
use super::{
    DomainPlace, Store,
    account_controls::ledger::HoldTables,
    agent_api_operations::ReceiptTables,
    agents::home::rows::CatalogTables,
    creation_receipts::home::ReceiptDomain,
    experiments::ExperimentTables,
    fixtures::drill::Step,
    ledger_place::Domain,
    machines::ledger::MachineTables,
    managed_calls::ledger::CallTables,
    notices::{ledger::NoticeTables, watches::WatchTables},
    runtime_incidents::SignalTables,
    session_marks::births::keyed::Keys,
    session_pinned_docs::home::PinTables,
    supply::{
        dispatch::Holds,
        home::{Collection, Portolan, Supply},
    },
    task_notifications::acknowledgements::AcknowledgementTables,
    tasks::TaskTables,
    workflows::ledger::WorkflowTables,
};
use crate::actor_ledger::{DEFAULT_WAL_CAP_FRAMES, HomeWriter, Ledger, RecoveryEvidence, Startup};
use anyhow::{Context as _, Result};
use std::{path::Path, sync::Arc};

mod group;
mod special;

type Answer = Result<&'static str>;

struct Trial {
    step: Step,
    store: Store,
    ledger: Ledger,
}

fn writer(store: &Store, home: &Path, initialize: bool) -> Result<Ledger> {
    let file = home.join("home.sqlite3");
    if !initialize {
        return Ok(Ledger::start(HomeWriter::open_before_start(
            home,
            DEFAULT_WAL_CAP_FRAMES,
        )?));
    }
    let (limit, startup) = if file.exists() {
        let db = super::ledger_place::open_read_only(home)?.context("missing copy")?;
        let (limit, epoch): (i64, i64) =
            db.query_row("SELECT daily_limit,epoch FROM home", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        (
            limit,
            Startup::Restore {
                epoch_floor: epoch.max(1),
            },
        )
    } else {
        (10, Startup::Live)
    };
    Ok(Ledger::start(HomeWriter::open_observed(
        home,
        limit,
        DEFAULT_WAL_CAP_FRAMES,
        startup,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
        Some(store.origins()),
    )?))
}

impl Trial {
    async fn start(step: Step) -> Result<Self> {
        let init = step.action == "initialize";
        let main = step.root.join("main.sqlite");
        let mode = if init && step.domain == "fixture" {
            "rwc"
        } else {
            "rw"
        };
        let url = format!("sqlite://{}?mode={mode}", main.display());
        let store = Store::connect(&url, step.root.join("artifacts")).await?;
        store.observe_origin(step.home.clone()).await?;
        if init {
            store.migrate().await?;
            if step.domain == "fixture" {
                store
                    .insert_session(&super::fixtures::session("drill"))
                    .await?;
                store.artifacts().put_bytes(b"image", "image/png")?;
            }
        }
        let ledger = writer(&store, &step.home, init)?;
        Ok(Self {
            step,
            store,
            ledger,
        })
    }

    async fn locate<D: Domain>(&self) -> Result<DomainPlace> {
        let s = &self.store;
        s.locate_domain::<D>(Some(self.step.home.clone())).await?;
        let side = s.place_of::<D>().await;
        if matches!(side, DomainPlace::Home | DomainPlace::Main) {
            s.connect_domain::<D>(&self.ledger).await?;
        }
        Ok(side)
    }

    // The two decoders compare every logical row even where the ledger uses
    // different names, column orders, object references or encodings.
    async fn check<D: Domain>(&self) -> Answer {
        let stay = self.store.stay::<D>().await?;
        let Some(home) = stay.home() else {
            return Ok("main");
        };
        let expected = D::read_main(&self.store).await?;
        let actual = home.read::<D, _>(D::read).await?;
        Ok(if actual == expected {
            "home"
        } else {
            "different"
        })
    }

    async fn domain<D: Domain>(&self) -> Answer {
        let (s, home, ledger, floor) = (
            &self.store,
            self.step.home.as_path(),
            &self.ledger,
            self.step.floor.as_path(),
        );
        let name = self.step.domain.as_str();
        let action = self.step.action.as_str();
        let side = match name {
            "births" | "dispatch" => {
                s.moved.write_receipts();
                let part = if name == "births" {
                    ReceiptDomain::Births
                } else {
                    ReceiptDomain::Dispatch
                };
                part.locate(s, home, ledger).await?
            }
            _ => self.locate::<D>().await?,
        };
        if matches!(side, DomainPlace::Lost | DomainPlace::Unreadable) {
            return Ok("refused");
        }
        if action == "forward" {
            if side == DomainPlace::Home {
                return Ok("already");
            }
            match name {
                "machines" => s.drill_machines(home, ledger, floor).await?,
                "holds" => s.move_holds(home, ledger, floor).await?,
                "catalog" => s.move_catalog_for_test(home, ledger, floor).await?,
                "experiments" => s.move_experiments_for_test(home, ledger, floor).await?,
                "births" | "dispatch" => {
                    let part = if name == "births" {
                        ReceiptDomain::Births
                    } else {
                        ReceiptDomain::Dispatch
                    };
                    part.move_home(s, home, ledger, floor).await?;
                }
                "pins" => s.move_pins_for_test(home, ledger, floor).await?,
                "incidents" => s.move_incidents_for_test(home, ledger, floor).await?,
                "receipts" => {
                    s.move_receipts_for_test(home, ledger, floor).await?;
                }
                "acknowledgements" => {
                    s.move_acknowledgements_for_test(home, ledger, floor)
                        .await?;
                }
                "supply" => Collection::Supply.drill(s, home, ledger, floor).await?,
                "portolan" => Collection::Portolan.drill(s, home, ledger, floor).await?,
                _ => return Ok("unsupported"),
            }
        } else if action == "back" {
            match name {
                "catalog" => s.return_catalog(ledger).await?,
                "experiments" => s.return_experiments(ledger).await?,
                "pins" => s.return_pins(ledger).await?,
                "receipts" => s.return_receipts(ledger).await?,
                "incidents" => s.return_incidents(ledger).await?,
                "births" => ReceiptDomain::Births.return_main(s, ledger).await?,
                "dispatch" => ReceiptDomain::Dispatch.return_main(s, ledger).await?,
                "supply" => Collection::Supply.return_to_main(s).await?,
                "portolan" => Collection::Portolan.return_to_main(s).await?,
                _ => return Ok("no return"),
            }
        }
        self.check::<D>().await
    }

    async fn work(&self) -> Answer {
        let s = &self.store;
        s.moved.write_work();
        let hold = s.hold_notices()?;
        s.locate_notices(Some(&self.step.home), Some(&self.step.floor))
            .await?;
        if s.notice_places()
            .await
            .iter()
            .any(|(_, p)| matches!(p, DomainPlace::Lost | DomainPlace::Unreadable))
        {
            return Ok("refused");
        }
        s.connect_notice_rows(&self.ledger).await?;
        match self.step.action.as_str() {
            "forward" if s.calls_have_moved().await? => return Ok("already"),
            "forward" => {
                s.move_notices_for_test(&hold, &self.step.home, &self.ledger, &self.step.floor)
                    .await?;
            }
            "back" => s.return_work(&hold, &self.ledger).await?,
            _ => {}
        }
        let first = self.check::<CallTables>().await?;
        for found in [
            self.check::<TaskTables>().await?,
            self.check::<WorkflowTables>().await?,
            self.check::<WatchTables>().await?,
            self.check::<NoticeTables>().await?,
        ] {
            if found != first {
                return Ok("different");
            }
        }
        Ok(first)
    }

    async fn run(&self) -> Answer {
        match self.step.domain.as_str() {
            "fixture" | "copy" => Ok("ok"),
            "catalog" => self.domain::<CatalogTables>().await,
            "receipts" => self.domain::<ReceiptTables>().await,
            "acknowledgements" => self.domain::<AcknowledgementTables>().await,
            "experiments" => self.domain::<ExperimentTables>().await,
            "pins" => self.domain::<PinTables>().await,
            "incidents" => self.domain::<SignalTables>().await,
            "machines" => self.domain::<MachineTables>().await,
            "holds" => self.domain::<HoldTables>().await,
            "births" => self.domain::<Keys>().await,
            "dispatch" => self.domain::<Holds>().await,
            "supply" => self.domain::<Supply>().await,
            "portolan" => self.domain::<Portolan>().await,
            "work" => self.work().await,
            name => self.special(name).await,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "only through components/store/tests/move-rehearsal/run.py"]
async fn step() -> Result<()> {
    let trial = Trial::start(Step::take()?).await?;
    let result = trial
        .run()
        .await
        .unwrap_or_else(|e| super::fixtures::drill::outcome(&e));
    trial.step.done(result)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn move_rehearsal_fixture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().to_owned();
    let home = root.join("ledger");
    std::fs::create_dir(&home)?;
    let floor = root.join("floor");
    std::fs::write(&floor, r#"{"schema":1,"readerSchema":1040}"#)?;
    let mut trial = Trial::start(Step {
        root,
        home,
        floor,
        action: "initialize".into(),
        domain: "fixture".into(),
    })
    .await?;
    trial.step.domain = "pins".into();
    trial.step.action = "forward".into();
    assert_eq!(trial.run().await?, "home");
    trial.step.action = "back".into();
    assert_eq!(trial.run().await?, "main");
    Ok(())
}

#[test]
fn move_rehearsal_controller() -> Result<()> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/move-rehearsal/test_run.py");
    let status = std::process::Command::new("python3")
        .arg("-IB")
        .arg(script)
        .status()?;
    anyhow::ensure!(status.success(), "rehearsal controller tests");
    Ok(())
}

#[test]
fn move_rehearsal_refusals_do_not_quote_rows() {
    use super::fixtures::drill::outcome;
    for domain in ["birth", "widgets", "usage", "plugin_journals"] {
        let why = super::ledger_place::NO_WITNESS;
        let error = anyhow::anyhow!("{domain} lost: {why}").context("private");
        assert_eq!(outcome(&error), "Home ledger missing or replaced");
    }
    for (message, reason) in [
        (
            "move the account registry first",
            "account registry must move first",
        ),
        ("a watch is not over", "a watch is still open"),
        (
            "missing transcript image private",
            "transcript image missing",
        ),
        ("private", "operation failed"),
    ] {
        assert_eq!(outcome(&anyhow::anyhow!(message)), reason);
    }
}
