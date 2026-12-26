//! The only way to write a session's widgets (docs/widgets.md).
//!
//! Every write that creates or changes a widget, records an interaction, or
//! queues a widget-originated prompt goes through an [`OrderedWidgetWrite`]:
//! the transcript generation the write was admitted under
//! ([`WidgetAdmission`]) together with the session's widget write order. The
//! store's write methods take one and check its generation inside their
//! transaction, so a write admitted before a Clear that committed since is
//! refused as `cleared`; nothing else can call them. Neither type can be built
//! outside this module: an admission comes from [`Store::admit_widget_write`]
//! (the generation now) or from a stored interaction record (the generation it
//! was recorded under), and an ordered write only from an admission.
//!
//! The order is one FIFO lock per session, created on first use and removed
//! once nobody holds or awaits it. Clear takes the same lock
//! ([`order_session_clear`]) from before its durable commit until the Hub has
//! reset, and every widget write commits and pushes its transcript notice
//! while it holds the lock. So a notice is either queued before Clear deletes
//! the transcript (and goes with it) or after the reset for a write admitted
//! after the Clear; a write admitted before it commits nothing.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use super::super::Store;
use anyhow::Result;

/// The transcript generation a widget write was admitted under.
#[derive(Clone, PartialEq, Eq)]
pub struct WidgetAdmission {
    session_id: String,
    generation: i64,
    pub(super) movement: Option<String>,
}

// The recorded widget sequences include this representation, also inside
// OrderedWidgetWrite. Keep the original admission when no Home move is named.
impl std::fmt::Debug for WidgetAdmission {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut admission = formatter.debug_struct("WidgetAdmission");
        admission
            .field("session_id", &self.session_id)
            .field("generation", &self.generation);
        if self.movement.is_some() {
            admission.field("movement", &self.movement);
        }
        admission.finish()
    }
}

impl WidgetAdmission {
    pub(in crate::store) fn recorded(session_id: String, generation: i64) -> Self {
        Self {
            session_id,
            generation,
            movement: None,
        }
    }

    /// The Home generation of a recovered click. Main has none.
    #[must_use]
    pub fn movement(&self) -> Option<&str> {
        self.movement.as_deref()
    }

    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    #[must_use]
    pub fn generation(&self) -> i64 {
        self.generation
    }
}

/// An admitted write holding its session's widget write order. Dropping it
/// releases the order; push the write's transcript notice before that.
pub struct OrderedWidgetWrite {
    pub(super) admission: WidgetAdmission,
    _order: SessionOrderGuard,
}

impl OrderedWidgetWrite {
    #[must_use]
    pub fn session_id(&self) -> &str {
        &self.admission.session_id
    }

    #[must_use]
    pub fn generation(&self) -> i64 {
        self.admission.generation
    }
}

impl std::fmt::Debug for OrderedWidgetWrite {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrderedWidgetWrite")
            .field("admission", &self.admission)
            .finish_non_exhaustive()
    }
}

impl Store {
    /// Admit a widget write now: capture the session's transcript
    /// generation. Call it when the request is admitted, before any slow
    /// work, and order the write later with [`Self::order_widget_write`].
    ///
    /// # Errors
    /// The generation cannot be read.
    pub async fn admit_widget_write(&self, session_id: &str) -> Result<WidgetAdmission> {
        Ok(WidgetAdmission {
            session_id: session_id.to_owned(),
            generation: self.session_widget_generation(session_id).await?,
            movement: None,
        })
    }

    /// Wait for the admitted write's session order, behind every earlier
    /// writer (and Clear) of that session only.
    pub async fn order_widget_write(&self, admission: &WidgetAdmission) -> OrderedWidgetWrite {
        OrderedWidgetWrite {
            admission: admission.clone(),
            _order: ORDER.lock(&admission.session_id).await,
        }
    }

    /// Admit and order a write in one step, for a write admitted at the
    /// moment it runs.
    ///
    /// # Errors
    /// The generation cannot be read.
    pub async fn widget_write_now(&self, session_id: &str) -> Result<OrderedWidgetWrite> {
        let order = ORDER.lock(session_id).await;
        Ok(OrderedWidgetWrite {
            admission: self.admit_widget_write(session_id).await?,
            _order: order,
        })
    }
}

/// Clear's hold on a session's widget write order.
pub struct ClearOrder {
    _order: SessionOrderGuard,
}

/// Take `session_id`'s widget write order for a Clear, from before its
/// durable commit until the Hub has reset.
pub async fn order_session_clear(session_id: &str) -> ClearOrder {
    ClearOrder {
        _order: ORDER.lock(session_id).await,
    }
}

static ORDER: LazyLock<SessionOrder> = LazyLock::new(SessionOrder::default);

type OrderLocks = HashMap<String, Arc<tokio::sync::Mutex<()>>>;

#[derive(Default)]
struct SessionOrder {
    locks: Arc<parking_lot::Mutex<OrderLocks>>,
}

struct SessionOrderGuard {
    // Declared first: the lock is released before the claim is dropped.
    _guard: tokio::sync::OwnedMutexGuard<()>,
    _claim: Claim,
}

/// A task's interest in a session's lock, from before it waits until after
/// it released it, also when the wait is cancelled. The last claim removes
/// the entry.
struct Claim {
    locks: Arc<parking_lot::Mutex<OrderLocks>>,
    session_id: String,
    lock: Option<Arc<tokio::sync::Mutex<()>>>,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut locks = self.locks.lock();
        drop(self.lock.take());
        // Claims are only made and dropped under the map lock, and a claim
        // releases its guard before it is dropped: only the map's own
        // reference left means nobody holds or awaits this lock.
        if locks
            .get(&self.session_id)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(&self.session_id);
        }
    }
}

impl SessionOrder {
    async fn lock(&self, session_id: &str) -> SessionOrderGuard {
        let claim = {
            let mut locks = self.locks.lock();
            if !locks.contains_key(session_id) {
                // An entry only the map references is free; a cancelled wait
                // can leave one behind its claim.
                locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            }
            let lock = Arc::clone(locks.entry(session_id.to_owned()).or_default());
            Claim {
                locks: Arc::clone(&self.locks),
                session_id: session_id.to_owned(),
                lock: Some(lock),
            }
        };
        let lock = Arc::clone(claim.lock.as_ref().expect("a live claim holds its lock"));
        SessionOrderGuard {
            _guard: lock.lock_owned().await,
            _claim: claim,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Each session's order is created on first use and forgotten once
    /// nothing holds or awaits it, also after a cancelled wait; waiters of
    /// one session are served in arrival order.
    #[tokio::test]
    async fn orders_are_per_session_and_forgotten_when_idle() {
        let order = SessionOrder::default();
        let active = |order: &SessionOrder| order.locks.lock().len();
        let a = order.lock("a").await;
        let b = order.lock("b").await;
        assert_eq!(active(&order), 2);
        // A cancelled wait leaves nothing behind.
        assert!(
            tokio::time::timeout(Duration::from_millis(20), order.lock("a"))
                .await
                .is_err()
        );
        drop(b);
        assert_eq!(active(&order), 1);
        let served = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let order = Arc::new(order);
        let mut waiters = Vec::new();
        for n in 0..3 {
            let (order, served) = (Arc::clone(&order), Arc::clone(&served));
            waiters.push(tokio::spawn(async move {
                let _held = order.lock("a").await;
                served.lock().push(n);
            }));
            // Each waiter queues before the next one starts.
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        drop(a);
        for waiter in waiters {
            waiter.await.unwrap();
        }
        assert_eq!(*served.lock(), vec![0, 1, 2]);
        assert_eq!(active(&order), 0);
    }

    /// A write admitted before a Clear keeps that generation however late it
    /// is ordered; admitting under the order reads the generation then.
    #[tokio::test]
    async fn admissions_keep_the_generation_they_captured() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", directory.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_session(&crate::store::fixtures::session("s1"))
            .await
            .unwrap();
        let admitted = store.admit_widget_write("s1").await.unwrap();
        store.clear_events("s1", 0).await.unwrap();
        let ordered = store.order_widget_write(&admitted).await;
        assert_eq!((ordered.session_id(), ordered.generation()), ("s1", 0));
        drop(ordered);
        assert_eq!(store.widget_write_now("s1").await.unwrap().generation(), 1);
    }
}
