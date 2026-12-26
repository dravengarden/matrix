//! Tells the owner that the holds of the accounts or the Machines are unavailable, see
//! `server::home_domains::doubts`.
//!
//! The ledger can be what is missing, so this uses none, and runs without a Home. It
//! remembers in the main Store what it has told, so a restart goes on with the same
//! incident, and the end is told once.
use serde::{Deserialize, Serialize};

use super::{
    Again, Alarm, Answer, Arc, Instant, JoinHandle, LIMIT, Look, POLL, Receiver, Result, STUCK,
    Store, alarm::Unavailable, millis, offer,
};
use crate::core::settings_keys::UNAVAILABLE_DOMAIN_PREFIX;

/// What the main Store keeps of one incident, until its end was accepted.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Told {
    opened_at_ms: i64,
    /// The beginning was accepted.
    told: bool,
    ended_at_ms: Option<i64>,
}

struct Doubt {
    domain: Unavailable,
    /// None until the main Store was asked.
    told: Option<Option<Told>>,
    /// The main Store does not know `told` yet.
    unsaved: bool,
    since: Option<Instant>,
}

pub(super) struct Doubts {
    store: Store,
    receiver: Arc<dyn Receiver>,
    home: String,
    all: [Doubt; 2],
    again: Option<Again>,
}

/// Call it once the domains were looked for. What is in its place before that looks as
/// if it was found.
pub(super) fn start(store: Store, receiver: Arc<dyn Receiver>, home: &str) -> JoinHandle<()> {
    let mut doubts = Doubts::new(store, receiver, home);
    tokio::spawn(async move {
        loop {
            doubts.pass(Instant::now()).await;
            tokio::time::sleep(POLL).await;
        }
    })
}

impl Doubts {
    pub(super) fn new(store: Store, receiver: Arc<dyn Receiver>, home: &str) -> Self {
        let doubt = |domain| Doubt {
            domain,
            told: None,
            unsaved: false,
            since: None,
        };
        Self {
            store,
            receiver,
            home: home.into(),
            all: [doubt(Unavailable::Holds), doubt(Unavailable::Machines)],
            again: None,
        }
    }

    pub(super) async fn pass(&mut self, now: Instant) {
        let mut offered = false;
        for doubt in &mut self.all {
            // A ledger that does not answer is as good as none.
            let available = doubt.is_available(&self.store);
            let available = tokio::time::timeout(LIMIT, available).await;
            let look = doubt.look(&self.store, available.unwrap_or(false), now);
            match tokio::time::timeout(LIMIT, look).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    let error = format!("{error:#}");
                    tracing::warn!(error, "nobody knows what the owner was told of a domain");
                }
                Err(error) => {
                    tracing::warn!(%error, "the store does not say in time what the owner was told")
                }
            }
            let waits = self.again.as_ref().is_some_and(|again| again.at > now);
            // A beginning or an end that the next process would not know is not told yet.
            let ready = !doubt.unsaved && !waits;
            let Some(alarm) = doubt.alarm(&self.home).filter(|_| ready) else {
                continue;
            };
            offered = true;
            match offer(self.receiver.as_ref(), &alarm).await {
                Answer::Accepted => {
                    self.again = None;
                    doubt.accepted(&alarm);
                    // If this fails or takes too long, the next pass does it.
                    let _ = tokio::time::timeout(LIMIT, doubt.save(&self.store)).await;
                }
                Answer::Ready => {}
                answer => {
                    tracing::warn!(?answer, "the alarm of a domain is offered again");
                    self.again = Some(Again::after(self.again.as_ref(), now));
                }
            }
        }
        if offered {
            self.receiver.looked(Look::Domains);
        }
    }
}

impl Doubt {
    fn key(&self) -> String {
        format!("{UNAVAILABLE_DOMAIN_PREFIX}{}", self.domain.name())
    }

    async fn is_available(&self, store: &Store) -> bool {
        match self.domain {
            Unavailable::Holds => store.holds_available().await,
            Unavailable::Machines => store.machines_available().await,
        }
    }

    /// Write down a change before anybody is told.
    async fn look(&mut self, store: &Store, available: bool, now: Instant) -> Result<()> {
        let mut told = match self.told {
            Some(told) => told,
            None => {
                let stored = store.get_setting(&self.key()).await?;
                stored.map_or(Ok(None), serde_json::from_value)?
            }
        };
        self.told = Some(told);
        let changed = if available {
            self.since = None;
            let open = told.as_mut().filter(|told| told.ended_at_ms.is_none());
            open.map(|told| told.ended_at_ms = Some(super::super::now_ms()))
                .is_some()
        } else {
            let since = *self.since.get_or_insert(now);
            let lasts = now.saturating_duration_since(since);
            // An end that nobody has yet is told first. A new incident comes after it.
            let new = told.is_none() && lasts >= STUCK;
            if new {
                let opened_at_ms = super::super::now_ms().saturating_sub(millis(lasts));
                tracing::error!(
                    domain = self.domain.name(),
                    command = "matrix operator home-domains",
                    "a domain is unavailable until a person has chosen its store"
                );
                told = Some(Told {
                    opened_at_ms,
                    told: false,
                    ended_at_ms: None,
                });
            }
            new
        };
        self.told = Some(told);
        self.unsaved |= changed;
        self.save(store).await
    }

    async fn save(&mut self, store: &Store) -> Result<()> {
        if self.unsaved {
            let told = serde_json::to_value(self.told.flatten())?;
            store.put_setting(&self.key(), &told).await?;
            self.unsaved = false;
        }
        Ok(())
    }

    /// The end comes after its beginning was accepted.
    fn alarm(&self, home: &str) -> Option<Alarm> {
        let told = self.told.flatten()?;
        let alarm = Alarm::unavailable(home, self.domain, told.opened_at_ms);
        match told.ended_at_ms {
            Some(at_ms) if told.told => Some(alarm.ended(at_ms)),
            _ => (!told.told).then_some(alarm),
        }
    }

    fn accepted(&mut self, alarm: &Alarm) {
        self.unsaved = true;
        if alarm.is_end() {
            self.told = Some(None);
        } else if let Some(Some(told)) = &mut self.told {
            told.told = true;
        }
    }
}
