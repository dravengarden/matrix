use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};

use parking_lot::Mutex;
use serde_json::Value;
use tokio::{
    sync::{Semaphore, SemaphorePermit, watch},
    time::{Duration, Instant},
};

use super::Failure;

type ScopeKey = (usize, u64);
type Shared = Result<Arc<Value>, Failure>;
const WAIT: Duration = Duration::from_secs(5);
const TOKEN: Duration = Duration::from_secs(1);
const BURST: Duration = Duration::from_secs(4);
const MAX_SCOPES: usize = 1024;
/// How long an answer is given again. New facts can change it, but a page asks
/// for the same numbers more than once in this time.
const FRESH: Duration = Duration::from_secs(15);
const MAX_PAGES: usize = 64;

pub(crate) static EVALS_READ: LazyLock<Admission> = LazyLock::new(Admission::new);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FlightKey {
    pub scope: ScopeKey,
    pub query: u64,
    pub registry_digest: String,
    pub complete_through_ms: i64,
}

struct Bucket {
    balance: Duration,
    updated: Instant,
}

impl Bucket {
    fn balance_at(&self, now: Instant) -> Duration {
        self.balance.saturating_add(now - self.updated).min(BURST)
    }
}

pub(crate) struct Admission {
    permits: Semaphore,
    scopes: Mutex<HashMap<ScopeKey, Bucket>>,
    flights: Mutex<HashMap<FlightKey, watch::Receiver<Option<Shared>>>>,
    pages: Mutex<HashMap<FlightKey, (Instant, Arc<Value>)>>,
}

impl Admission {
    fn new() -> Self {
        Self {
            permits: Semaphore::new(2),
            scopes: Mutex::default(),
            flights: Mutex::default(),
            pages: Mutex::default(),
        }
    }

    fn take(&self, scope: ScopeKey, now: Instant) -> bool {
        let mut scopes = self.scopes.lock();
        scopes.retain(|_, bucket| bucket.balance_at(now) < BURST);
        if scopes.len() >= MAX_SCOPES && !scopes.contains_key(&scope) {
            return false;
        }
        let bucket = scopes.entry(scope).or_insert(Bucket {
            balance: BURST,
            updated: now,
        });
        let Some(balance) = bucket.balance_at(now).checked_sub(TOKEN) else {
            return false;
        };
        bucket.balance = balance;
        bucket.updated = now;
        true
    }

    pub async fn admit(&self, scope: ScopeKey) -> Result<SemaphorePermit<'_>, Failure> {
        if !self.take(scope, Instant::now()) {
            return Err(Failure::Busy);
        }
        match tokio::time::timeout(WAIT, self.permits.acquire()).await {
            Ok(Ok(permit)) => Ok(permit),
            Ok(Err(error)) => {
                tracing::warn!(%error, "evals reader semaphore closed");
                Err(Failure::Unavailable)
            }
            Err(_) => Err(Failure::Busy),
        }
    }

    pub fn join(&self, key: FlightKey) -> Flight<'_> {
        let mut flights = self.flights.lock();
        if let Some((at, page)) = self.pages.lock().get(&key)
            && at.elapsed() < FRESH
        {
            return Flight::Ready(Arc::clone(page));
        }
        if let Some(receiver) = flights.get(&key) {
            return Flight::Follow(receiver.clone());
        }
        let (sender, receiver) = watch::channel(None);
        flights.insert(key.clone(), receiver);
        Flight::Lead(Leader {
            admission: self,
            key,
            sender,
        })
    }
}

pub(crate) enum Flight<'a> {
    Ready(Arc<Value>),
    Lead(Leader<'a>),
    Follow(watch::Receiver<Option<Shared>>),
}

pub(in crate::server::evals) async fn follow(
    deadline: Instant,
    mut receiver: watch::Receiver<Option<Shared>>,
) -> Shared {
    match tokio::time::timeout_at(deadline, receiver.wait_for(Option::is_some)).await {
        Ok(Ok(result)) => result.clone().ok_or(Failure::Unavailable)?,
        Ok(Err(error)) => {
            tracing::debug!(%error, "evals read ended before publishing a result");
            Err(Failure::Unavailable)
        }
        Err(_) => Err(Failure::Unavailable),
    }
}

pub(crate) struct Leader<'a> {
    admission: &'a Admission,
    key: FlightKey,
    sender: watch::Sender<Option<Shared>>,
}

impl Leader<'_> {
    pub fn publish(self, result: Result<Value, Failure>) -> Shared {
        let result = result.map(Arc::new);
        if let Ok(page) = &result
            && page["budget"]["exhausted"] == serde_json::json!([])
        {
            let mut pages = self.admission.pages.lock();
            pages.retain(|_, (at, _)| at.elapsed() < FRESH);
            if pages.len() < MAX_PAGES {
                pages.insert(self.key.clone(), (Instant::now(), Arc::clone(page)));
            }
        }
        self.sender.send_replace(Some(result.clone()));
        result
    }
}

impl Drop for Leader<'_> {
    fn drop(&mut self) {
        self.admission.flights.lock().remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn evals_reader_admission_bounds_permits_and_refills_each_scope() {
        let admission = Admission::new();
        let first = admission.admit((0, 1)).await.unwrap();
        let second = admission.admit((0, 2)).await.unwrap();
        assert!(matches!(admission.admit((0, 3)).await, Err(Failure::Busy)));
        drop((first, second));
        for _ in 0..4 {
            drop(admission.admit((0, 4)).await.unwrap());
        }
        assert!(matches!(admission.admit((0, 4)).await, Err(Failure::Busy)));
        assert!(admission.admit((0, 5)).await.is_ok());
        tokio::time::advance(TOKEN).await;
        assert!(admission.admit((0, 4)).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn evals_coalesces_the_same_read_and_keeps_only_whole_answers() {
        let admission = Admission::new();
        let mut key = FlightKey {
            scope: (0, 1),
            query: 2,
            registry_digest: "digest".into(),
            complete_through_ms: 3,
        };
        let Flight::Lead(leader) = admission.join(key.clone()) else {
            panic!("first request must lead");
        };
        let Flight::Follow(mut follower) = admission.join(key.clone()) else {
            panic!("matching in-flight request must follow");
        };
        key.complete_through_ms += 1;
        assert!(matches!(admission.join(key.clone()), Flight::Lead(_)));
        key.complete_through_ms -= 1;
        let expected = leader
            .publish(Ok(serde_json::json!({"sessions": []})))
            .unwrap();
        let actual = follower
            .wait_for(Option::is_some)
            .await
            .unwrap()
            .clone()
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&expected, &actual));
        // Only an answer that says that no metric ran out of its budget is kept.
        let Flight::Lead(leader) = admission.join(key.clone()) else {
            panic!("an answer without a budget must not be kept");
        };
        let whole = serde_json::json!({"budget": {"exhausted": []}});
        let whole = leader.publish(Ok(whole)).unwrap();
        let Flight::Ready(kept) = admission.join(key.clone()) else {
            panic!("the answer must be kept");
        };
        assert!(Arc::ptr_eq(&whole, &kept));
        tokio::time::advance(FRESH).await;
        assert!(matches!(admission.join(key), Flight::Lead(_)));
    }
}
