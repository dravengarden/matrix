//! The project placement, the receipts of the Agent API, the definitions of the
//! experiments, the catalog, the pinned documents, the incidents and the deliveries of
//! notifications, in their first place or in the Home ledger.
//!
//! A start only finds out where each of them is and serves it from there. A
//! person moves one through the local operator endpoint of the running
//! Controller, and takes the placement or the catalog back. The library and the
//! sign-ins are moved by the next start, which the endpoint only asks for it.
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
    time::Instant,
};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{sync::Mutex, task::spawn_blocking};

use super::{
    actor_commands::Source, catalog, home_admission_http::HomeAdmissionHttpService,
    notifications::Deliveries, principal, work_commands,
};
use crate::{
    actor_ledger::Ledger,
    ledger_format,
    project_placement::{self, Places},
    serve_args::ServeArgs,
    store::{
        DomainPlace, Store,
        agents::home::{place::CatalogCommands, restored::Keep},
        notices::start::NoticeHold,
        session_pinned_docs::home::PinCommands,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Placement,
    Receipts,
    Experiments,
    /// Agents, what they may use, and routes.
    Catalog,
    PinnedDocuments,
    Incidents,
    /// Pushes that wait. They do not move back.
    Notifications,
    /// Folders, places, drafts and Trash. Only a start moves them.
    Library,
    /// Who may sign in. They go to a file beside the main Store and not into the
    /// ledger. Only a start moves them, and they do not move back.
    SignIns,
    /// Calls, commands, workflows, watches, approvals and all their notices. Only a
    /// start moves them.
    Work,
    Usage,
}

impl Domain {
    const ALL: [Self; 10] = [
        Self::Placement,
        Self::Receipts,
        Self::Experiments,
        Self::Catalog,
        Self::PinnedDocuments,
        Self::Incidents,
        Self::Notifications,
        Self::Library,
        Self::SignIns,
        Self::Work,
    ];

    const fn format(self) -> u32 {
        match self {
            Self::Placement => ledger_format::PLACEMENT,
            Self::Receipts => ledger_format::RECEIPTS,
            Self::Experiments => ledger_format::EXPERIMENTS,
            Self::Catalog => ledger_format::CATALOG,
            Self::PinnedDocuments => ledger_format::PINS,
            Self::Incidents => ledger_format::INCIDENTS,
            Self::Notifications => ledger_format::NOTIFICATIONS,
            Self::Library => ledger_format::LIBRARY,
            Self::SignIns => ledger_format::AUTH,
            Self::Work => ledger_format::WORK,
            Self::Usage => ledger_format::USAGE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// Back to the first place.
    Main,
    Home,
}

impl Target {
    const fn place(self) -> DomainPlace {
        match self {
            Self::Main => DomainPlace::Main,
            Self::Home => DomainPlace::Home,
        }
    }
}

/// Where the placement can be, and the host's floor.
#[derive(Clone)]
pub struct Files {
    places: Places,
    floor: Option<PathBuf>,
}

/// Open the placement where it is, before anything reads it.
///
/// # Errors
/// When the Home configuration, the data directory or the file is damaged.
pub fn open_placement(args: &ServeArgs) -> anyhow::Result<(project_placement::Store, Files)> {
    let files = Files {
        places: Places {
            directory: args.data_dir.clone(),
            home: super::startup_restore::home_directory(args)?,
        },
        floor: args.ledger_reader_floor.clone(),
    };
    let source = files.places.locate()?;
    let default = args.execution_runtime_machine.clone();
    Ok((project_placement::Store::open(source, default)?, files))
}

/// Before anything else starts: hold the notices, if this start was asked to move the
/// work of the sessions or has to open the Home that has it. Otherwise nothing waits.
pub async fn hold_work(store: Option<&Store>, files: &Files) -> Option<NoticeHold> {
    let held = store?.hold_notices_at_start(files.floor.as_deref()).await;
    held.unwrap_or_else(|error| {
        let error = format!("{error:#}");
        tracing::error!(error, "notices are in use, so nothing moves in this start");
        None
    })
}

/// If a person has asked for it, move the calls, tasks, workflows, watches and notices
/// into the open Home, or back, before their first use. If that is refused or fails,
/// all of them stay where they are, and the start goes on. Nothing is sent or started.
pub async fn move_work(
    store: Option<&Store>,
    hold: Option<&NoticeHold>,
    files: &Files,
    home: &Arc<HomeAdmissionHttpService>,
) {
    let (Some(store), Some(hold)) = (store, hold) else {
        return;
    };
    let moved = async {
        let ledger = home.ledger().await.context("the Home has no ledger")?;
        let directory = files.places.home.as_deref();
        let directory = directory.context("no Home is configured")?;
        let floor = files.floor.as_deref();
        store.move_asked_work(hold, directory, &ledger, floor).await;
        anyhow::Ok(())
    };
    if let Err(error) = moved.await {
        tracing::error!(
            error = format!("{error:#}"),
            "calls, tasks, workflows, watches and notices could not move"
        );
    }
}

/// A reader must settle usage before any collector can acknowledge events.
pub async fn start_usage(
    store: Option<&Store>,
    files: &Files,
    home: Option<&Arc<HomeAdmissionHttpService>>,
) {
    if ledger_format::READER < ledger_format::USAGE {
        return;
    }
    let Some(store) = store.filter(|store| store.backend_name() == "sqlite") else {
        return;
    };
    let ledger = match home {
        Some(service) => service.ledger().await,
        None => None,
    };
    store
        .start_usage(
            files.places.home.as_deref(),
            ledger.as_ref(),
            files.floor.as_deref(),
        )
        .await;
}

struct Parts {
    store: Store,
    placement: project_placement::Store,
    files: Files,
    ledger: Ledger,
    catalogs: Arc<dyn CatalogCommands>,
    pins: Arc<dyn PinCommands>,
    deliveries: Arc<Deliveries>,
    home: Weak<HomeAdmissionHttpService>,
}

pub struct HomeDomains {
    parts: Arc<Parts>,
    /// Held during a move, by its task.
    moving: Arc<Mutex<()>>,
}

/// Give each domain that is in the ledger the open Home. A failure leaves it
/// readable or unavailable, and never moves it.
pub async fn connect(
    store: Option<&Store>,
    placement: &project_placement::Store,
    files: Files,
    deliveries: &Arc<Deliveries>,
    home: &Arc<HomeAdmissionHttpService>,
    sessions: Arc<Source>,
) -> Option<Arc<HomeDomains>> {
    let parts = Arc::new(Parts {
        store: store?.clone(),
        placement: placement.clone(),
        files,
        ledger: home.ledger().await?,
        catalogs: catalog::commands(home),
        pins: principal::pin_commands(home),
        deliveries: Arc::clone(deliveries),
        home: Arc::downgrade(home),
    });
    for domain in Domain::ALL {
        if domain == Domain::Notifications {
            // Delivery starts with it, so `notifications::connect` does it later.
            continue;
        }
        if let Err(error) = parts.connect(domain).await {
            tracing::error!(
                ?domain,
                error = format!("{error:#}"),
                "a domain is not connected to the Home"
            );
        }
    }
    let work = work_commands::commands(home, work_commands::Sessions(sessions));
    if let Err(error) = parts.store.connect_work(&parts.ledger, work).await {
        tracing::error!(
            error = format!("{error:#}"),
            "calls, tasks, workflows, watches or notices are not connected to the Home"
        );
    }
    Some(Arc::new(HomeDomains {
        parts,
        moving: Arc::default(),
    }))
}

impl HomeDomains {
    /// The open ledger and the host's floor.
    #[must_use]
    pub fn ledger(&self) -> (Ledger, Option<PathBuf>) {
        (self.parts.ledger.clone(), self.parts.files.floor.clone())
    }
}

impl Parts {
    /// Run `work` on the placement, which blocks.
    async fn placement<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let parts = Arc::clone(self);
        spawn_blocking(move || work(&parts)).await?
    }

    async fn connect(self: &Arc<Self>, domain: Domain) -> anyhow::Result<()> {
        match domain {
            Domain::Usage => Ok(()),
            Domain::Placement => {
                self.placement(|own| own.placement.connect(&own.files.places, &own.ledger))
                    .await
            }
            Domain::Receipts => self.store.connect_receipts(&self.ledger).await,
            Domain::Experiments => self.store.connect_experiments(&self.ledger).await,
            Domain::Catalog => {
                let commands = Arc::clone(&self.catalogs);
                self.store.connect_catalog(&self.ledger, commands).await
            }
            Domain::PinnedDocuments => {
                let commands = Arc::clone(&self.pins);
                self.store.connect_pins(&self.ledger, commands).await
            }
            Domain::Incidents => self.store.connect_incidents(&self.ledger).await,
            Domain::Notifications => {
                let home = self.home.upgrade().context("the Home has closed")?;
                self.deliveries
                    .connect(Some(&self.store), Some(&home))
                    .await
            }
            // `library::start` does it, once everything else is connected, and
            // `connect` the work.
            Domain::Library | Domain::Work => Ok(()),
            // The start has found them, before the Home was open.
            Domain::SignIns => Ok(()),
        }
    }

    async fn place(self: &Arc<Self>, domain: Domain) -> anyhow::Result<DomainPlace> {
        Ok(match domain {
            Domain::Placement => self.placement(|own| Ok(own.placement.place())).await?,
            Domain::Receipts => self.store.receipts_place().await,
            Domain::Experiments => self.store.definitions_place().await,
            Domain::Catalog => self.store.catalog_domain_place().await,
            Domain::PinnedDocuments => self.store.pins_place().await,
            Domain::Incidents => self.store.incidents_place().await,
            Domain::Notifications => self.deliveries.domain_place(),
            Domain::Library => self.store.library_place().await,
            Domain::SignIns => self.store.sign_ins_place(),
            Domain::Work => self.store.work_place().await,
            Domain::Usage => self.store.usage_place().await,
        })
    }

    async fn move_to(
        self: &Arc<Self>,
        domain: Domain,
        target: Target,
        accept: Option<String>,
    ) -> anyhow::Result<()> {
        if let Some(accept) = accept {
            return match domain {
                Domain::Catalog | Domain::Usage => {
                    let keep = match target {
                        Target::Main => Keep::Main,
                        Target::Home => Keep::Home,
                    };
                    if domain == Domain::Usage {
                        let home = self
                            .files
                            .places
                            .home
                            .as_deref()
                            .context("missing usage Home")?;
                        return self
                            .store
                            .settle_usage(
                                home,
                                &self.ledger,
                                self.files.floor.as_deref(),
                                keep,
                                &accept,
                            )
                            .await;
                    }
                    self.store.settle_catalog(&self.ledger, keep, &accept).await
                }
                Domain::PinnedDocuments if target == Target::Home => {
                    self.store.settle_pins(&accept).await
                }
                Domain::PinnedDocuments => anyhow::bail!(
                    "the old rows lack every later change; \
                     restore the main Store and the ledger from the same backup"
                ),
                _ => anyhow::bail!("this domain cannot differ"),
            };
        }
        if domain == Domain::Library {
            return self.store.ask_library(target.place()).await;
        }
        if domain == Domain::SignIns {
            let floor = self.files.floor.as_deref();
            return self.store.ask_sign_ins(target.place(), floor).await;
        }
        if domain == Domain::Work {
            let floor = self.files.floor.as_deref();
            return self.store.ask_work(target.place(), floor).await;
        }
        if domain == Domain::Usage {
            return self
                .store
                .ask_usage(target.place(), self.files.floor.as_deref())
                .await;
        }
        let mut place = self.place(domain).await?;
        if place == DomainPlace::Unreadable {
            // The last move may have ended with this, and with its commit.
            self.connect(domain).await?;
            place = self.place(domain).await?;
        }
        if place == target.place() {
            return Ok(());
        }
        let ledger = &self.ledger;
        if target == Target::Main {
            return match domain {
                Domain::Usage => unreachable!("only at start"),
                Domain::Placement => {
                    self.placement(|own| own.placement.move_to_file(&own.files.places, &own.ledger))
                        .await
                }
                Domain::Catalog => self.store.return_catalog(ledger).await,
                // A row that is deleted during the way back, or a mark that is not
                // removed at its end, would leave the main Store with wrong rows.
                Domain::Receipts
                | Domain::Experiments
                | Domain::PinnedDocuments
                | Domain::Incidents => anyhow::bail!(NO_WAY_BACK),
                Domain::Notifications => anyhow::bail!(
                    "waiting pushes do not move back; \
                     every release that may run here sends them from the ledger"
                ),
                Domain::Library | Domain::SignIns | Domain::Work => {
                    unreachable!("a start moves them")
                }
            };
        }
        let (Some(home), Some(floor)) = (&self.files.places.home, &self.files.floor) else {
            anyhow::bail!("rollback_release_unverified: the host records no floor");
        };
        match domain {
            Domain::Usage => unreachable!("only at start"),
            Domain::Placement => {
                let floor = floor.clone();
                self.placement(move |own| {
                    own.placement
                        .move_to_home(&own.files.places, &own.ledger, &floor)
                })
                .await
            }
            Domain::Receipts => {
                let moved = self.store.move_receipts(home, ledger, floor).await?;
                tracing::info!(?moved, "the receipts are in the Home ledger");
                Ok(())
            }
            Domain::Experiments => self.store.move_experiments(home, ledger, floor).await,
            Domain::Catalog => self.store.move_catalog(home, ledger, floor).await,
            Domain::PinnedDocuments => self.store.move_pins(home, ledger, floor).await,
            Domain::Incidents => self.store.move_incidents(home, ledger, floor).await,
            Domain::Notifications => {
                let service = self.home.upgrade().context("the Home has closed")?;
                let moving = self.store.move_notifications(ledger, floor);
                self.deliveries
                    .move_there(&self.store, &service, moving)
                    .await
            }
            Domain::Library | Domain::SignIns | Domain::Work => unreachable!("a start moves them"),
        }
    }
}

const NO_WAY_BACK: &str = "this domain does not move back, and nothing has changed; \
     every release that may run here serves it from the ledger";

/// Another move has not ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Busy;

impl HomeDomains {
    /// Where everything is, and what may move. Waits for a move that runs.
    ///
    /// # Errors
    /// When the placement cannot be asked.
    pub async fn status(&self) -> anyhow::Result<Value> {
        drop(self.moving.lock().await);
        let floor = self.parts.files.floor.as_deref();
        let floor = floor.map_or(0, ledger_format::reader_floor);
        let mut domains = serde_json::Map::new();
        let usage = (ledger_format::READER >= ledger_format::USAGE).then_some(Domain::Usage);
        for domain in Domain::ALL.into_iter().chain(usage) {
            let format = domain.format();
            let mut shown = json!({
                "place": self.parts.place(domain).await?,
                "format": format,
                "may_move": ledger_format::WRITES.contains(&format) && floor >= format,
            });
            let difference = match domain {
                Domain::Catalog => self.parts.store.catalog_difference().await?,
                Domain::Usage => {
                    self.parts
                        .store
                        .usage_difference(&self.parts.ledger)
                        .await?
                }
                Domain::PinnedDocuments => self.parts.store.pins_difference().await?,
                _ => None,
            };
            if let Some(difference) = difference {
                shown["difference"] = difference;
            }
            if domain == Domain::Library {
                // The orders of the sidebar follow the contents, and stay there.
                shown["orders_in_home"] = self.parts.store.library_is_home().await.into();
                if let Some(asked) = self.parts.store.library_asked().await? {
                    shown["asked"] = serde_json::to_value(asked)?;
                }
            }
            if domain == Domain::SignIns
                && let Some(asked) = self.parts.store.sign_ins_asked().await?
            {
                shown["asked"] = serde_json::to_value(asked)?;
            }
            if domain == Domain::Work
                && let Some(asked) = self.parts.store.work_asked().await?
            {
                shown["asked"] = serde_json::to_value(asked)?;
            }
            if domain == Domain::Usage
                && let Some(asked) = self.parts.store.usage_asked().await?
            {
                shown["asked"] = serde_json::to_value(asked)?;
            }
            let name = serde_json::to_value(domain)?;
            domains.insert(name.as_str().unwrap_or_default().to_owned(), shown);
        }
        // The parts of `work`, which move together.
        let at_start: serde_json::Map<_, _> = (self.parts.store.notice_places().await)
            .into_iter()
            .map(|(name, place)| (name.to_owned(), json!({ "place": place })))
            .collect();
        Ok(json!({
            "schema": 1,
            "reader": ledger_format::READER,
            "writes": ledger_format::WRITES,
            "floor": floor,
            "domains": domains,
            "at_start": at_start,
        }))
    }

    /// Move one domain. It runs in a task of its own, so a caller who goes
    /// away does not cut it in two. A domain that is there already stays.
    ///
    /// # Errors
    /// `Busy` while another move runs. The inner error is that of the move.
    pub async fn move_to(
        &self,
        domain: Domain,
        target: Target,
    ) -> Result<anyhow::Result<()>, Busy> {
        self.run(domain, target, None).await
    }

    /// Go on with the rows of `target`, after a restore that left two copies
    /// from different times. `accept` is what the status shows for them.
    ///
    /// # Errors
    /// Like `move_to`.
    pub async fn settle(
        &self,
        domain: Domain,
        target: Target,
        accept: String,
    ) -> Result<anyhow::Result<()>, Busy> {
        self.run(domain, target, Some(accept)).await
    }

    async fn run(
        &self,
        domain: Domain,
        target: Target,
        accept: Option<String>,
    ) -> Result<anyhow::Result<()>, Busy> {
        let Ok(moving) = Arc::clone(&self.moving).try_lock_owned() else {
            return Err(Busy);
        };
        let parts = Arc::clone(&self.parts);
        let moved = tokio::spawn(async move {
            let _moving = moving;
            let started = Instant::now();
            let moved = parts.move_to(domain, target, accept).await;
            let took_ms = started.elapsed().as_millis();
            match &moved {
                Ok(()) if matches!(domain, Domain::Library | Domain::Work | Domain::Usage) => {}
                Ok(()) => tracing::info!(?domain, ?target, took_ms, "a domain was moved"),
                Err(error) => tracing::error!(
                    ?domain,
                    ?target,
                    took_ms,
                    error = format!("{error:#}"),
                    "a domain was not moved"
                ),
            }
            moved
        });
        Ok(moved.await.unwrap_or_else(|error| Err(error.into())))
    }
}

#[cfg(test)]
mod tests;
