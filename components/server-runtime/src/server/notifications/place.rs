//! Where deliveries are kept: in the main Store, or in the Home ledger, where
//! the user's actor decides and each push is one of its effects.
use std::sync::{Arc, Weak, atomic::Ordering};

use anyhow::{Context as _, Result, ensure};
use futures::future::BoxFuture;
use serde_json::json;
use tokio::{
    sync::{Mutex, watch},
    task::spawn_blocking,
};

use super::{COUNTERS, RETENTION_MS, now_ms, send_group};
use crate::actor_ledger::{EffectOutcome, Ledger, WriteClass};
use crate::actor_runtime::{EffectHandler, EffectHandlers, EffectReply, EffectRequest};
use crate::config::schema::NOTIFICATIONS_DELIVERY;
use crate::server::{AppState, home_admission_http::HomeAdmissionHttpService, principal};
use crate::store::task_notifications::{
    Delivery, Intent,
    ledger::{self, Command, NotificationTables, Outcome},
};
use crate::store::{DomainPlace, Store};

/// All effects of the Home share 8 places. A push service that does not answer
/// must leave some to the others. What does not fit is due again. A push that
/// has reported needs no place, even if its actor could not take the report.
pub(super) const MAX_OPEN: usize = 6;

pub enum Place {
    Main,
    Home(Home),
}

impl Place {
    /// When the oldest work that still waits was due. A push that never
    /// reports keeps its deliveries here.
    pub(super) async fn oldest_due(&self, store: &Store) -> Result<Option<i64>> {
        let Self::Home(home) = self else {
            return store.oldest_due_notification(true).await;
        };
        let ledger = home.ledger.clone();
        let here = spawn_blocking(move || ledger.read(ledger::oldest_due)).await??;
        let outbox = store.oldest_due_notification(false).await?;
        Ok(here.into_iter().chain(outbox).min())
    }
}

pub struct Home {
    ledger: Ledger,
    service: Weak<HomeAdmissionHttpService>,
}

impl Home {
    pub(super) async fn command(&self, owner: &str, command: Command) -> Result<()> {
        let home = self.service.upgrade().context("the Home has closed")?;
        principal::notify(&home, owner, command).await
    }

    pub(super) async fn take(&self, intent: Intent, audience: Vec<String>, now: i64) -> Result<()> {
        let owner = intent.owner_user_id.clone();
        self.command(&owner, Command::take(intent, audience, now))
            .await
    }

    pub(super) async fn due(&self, now: i64, limit: i64) -> Result<Vec<Delivery>> {
        let ledger = self.ledger.clone();
        spawn_blocking(move || ledger.read(|db| ledger::due(db, now, limit))).await?
    }

    /// How many more pushes may start now.
    pub(super) async fn room(&self) -> Result<usize> {
        let ledger = self.ledger.clone();
        let open = spawn_blocking(move || ledger.read(ledger::open_pushes)).await??;
        Ok(MAX_OPEN.saturating_sub(open))
    }

    async fn claimed(&self, push: String) -> Result<Vec<Delivery>> {
        let ledger = self.ledger.clone();
        spawn_blocking(move || ledger.read(|db| ledger::claimed(db, &push))).await?
    }

    pub(super) async fn prune(&self, now: i64) -> Result<()> {
        self.ledger
            .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
                ledger::prune(tx, now - RETENTION_MS)
            })
            .await
    }
}

/// Where deliveries are kept now, and the passes that use it.
#[derive(Default)]
pub struct Deliveries {
    /// None until it is known. Then nothing is delivered.
    pub(super) place: watch::Sender<Option<Arc<Place>>>,
    /// Held by each pass, and by a move.
    pub(super) pass: Mutex<()>,
}

impl Deliveries {
    fn found(&self, found: Result<Place>) -> Result<()> {
        let (code, place, result) = match found {
            Ok(place @ Place::Main) => (1, Some(place), Ok(())),
            Ok(place @ Place::Home(_)) => (2, Some(place), Ok(())),
            Err(error) => (0, None, Err(error)),
        };
        COUNTERS.place.store(code, Ordering::Relaxed);
        self.place.send_replace(place.map(Arc::new));
        result
    }

    /// Find out where the deliveries are.
    ///
    /// # Errors
    /// When the ledger cannot tell. Then nothing is delivered.
    pub async fn connect(
        &self,
        store: Option<&Store>,
        home: Option<&Arc<HomeAdmissionHttpService>>,
    ) -> Result<()> {
        let _pass = self.pass.lock().await;
        self.found(find(store, home).await)
    }

    /// Where they are, without looking again.
    pub fn domain_place(&self) -> DomainPlace {
        match self.place.borrow().as_deref() {
            None => DomainPlace::Unreadable,
            Some(Place::Main) => DomainPlace::Main,
            Some(Place::Home(_)) => DomainPlace::Home,
        }
    }

    /// Let `moving` store the pending deliveries in the ledger, between two
    /// passes. No push is on its way then, because a pass in the main Store
    /// waits for its own.
    ///
    /// # Errors
    /// When they did not move, or the ledger cannot tell.
    pub async fn move_there(
        &self,
        store: &Store,
        home: &Arc<HomeAdmissionHttpService>,
        moving: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        let _pass = self.pass.lock().await;
        let moved = moving.await;
        // The ledger decides, also when the answer was lost.
        self.found(find(Some(store), Some(home)).await)?;
        if self.domain_place() == DomainPlace::Home {
            return Ok(());
        }
        moved.and_then(|()| anyhow::bail!("the move left no trace"))
    }
}

#[cfg(test)]
impl Deliveries {
    /// Let one more push wait in the ledger.
    pub(in crate::server) async fn wait_for_test(
        service: &Arc<HomeAdmissionHttpService>,
        number: usize,
    ) {
        let take = Command::Take {
            dedupe_key: format!("new-{number}"),
            session: "one".into(),
            category: "input".into(),
            destination: "call:1".into(),
            marker: "1".into(),
            expires_at_ms: i64::MAX,
            endpoints: vec!["phone".into()],
            at_ms: 1,
        };
        principal::notify(service, "owner", take).await.unwrap();
    }
}

/// Decide where this process keeps deliveries. Delivery starts only now, so no
/// pass can use the wrong place. If the ledger cannot tell, nothing is delivered.
pub async fn connect(state: &AppState, home: Option<&Arc<HomeAdmissionHttpService>>) {
    let deliveries = &state.notifications.deliveries;
    if let Err(error) = deliveries.connect(state.store.as_ref(), home).await {
        tracing::error!(
            error = format!("{error:#}"),
            "notification delivery is unavailable"
        );
    }
}

async fn find(
    store: Option<&Store>,
    home: Option<&Arc<HomeAdmissionHttpService>>,
) -> Result<Place> {
    let Some(store) = store else {
        return Ok(Place::Main);
    };
    let opened = match home {
        Some(service) => service.ledger().await.map(|ledger| (service, ledger)),
        None => None,
    };
    let Some((service, ledger)) = opened else {
        // The rows left behind by the move were sent long ago.
        ensure!(
            !store.notifications_may_have_moved().await?,
            "the deliveries are in the Home, which is not here"
        );
        return Ok(Place::Main);
    };
    let tables = ledger.clone();
    spawn_blocking(move || tables.install_core::<NotificationTables>()).await??;
    let read = ledger.clone();
    let moved = spawn_blocking(move || read.read(ledger::moved)).await??;
    store.note_notifications_moved(moved).await?;
    Ok(if moved {
        Place::Home(Home {
            ledger,
            service: Arc::downgrade(service),
        })
    } else {
        Place::Main
    })
}

/// Sends one push. It is repeatable: the push service sees the same topic and
/// the device the same tag each time, so a repeat replaces the first banner. It
/// asks again before each send whether the push is still wanted.
struct Push(Arc<AppState>);

pub fn handlers(handlers: EffectHandlers, state: &Arc<AppState>) -> EffectHandlers {
    handlers.with(principal::COMPONENT, principal::PUSH, Push(state.clone()))
}

impl EffectHandler for Push {
    fn sends_prompt(&self) -> bool {
        false
    }

    /// Otherwise each restart repeats the pushes on their way.
    fn finishes(&self) -> bool {
        true
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let state = &self.0;
            let store = state.store.as_ref().context("no store")?;
            let place = state.notifications.deliveries.place.borrow().clone();
            let Some(Place::Home(home)) = place.as_deref() else {
                anyhow::bail!("deliveries are not in the Home");
            };
            if request.attempt_generation > 1 {
                COUNTERS.repeated.fetch_add(1, Ordering::Relaxed);
            }
            let group = home.claimed(request.effect_id).await?;
            let outcomes = match group.first().map(|first| first.endpoint_sha256.clone()) {
                None => Vec::new(),
                // Switched off after the push was decided. It waits as before.
                Some(_) if !state.service_config.get(&NOTIFICATIONS_DELIVERY) => {
                    let again = |delivery: Delivery| {
                        let attempts = delivery.attempts;
                        let at_ms = now_ms();
                        (delivery, Outcome::Again { attempts, at_ms })
                    };
                    group.into_iter().map(again).collect()
                }
                Some(endpoint) => send_group(state, store, &endpoint, group).await?,
            };
            let outcomes: Vec<(String, Outcome)> = outcomes
                .into_iter()
                .map(|(delivery, outcome)| (delivery.intent.dedupe_key, outcome))
                .collect();
            Ok(EffectReply {
                outcome: EffectOutcome::Applied,
                actual_minor: 0,
                result: json!(outcomes),
            })
        })
    }
}
