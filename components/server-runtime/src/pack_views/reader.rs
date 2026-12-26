//! One scoped, bounded snapshot. Admission precedes collection and covers the
//! entire lifetime of the isolated worker, including a detached comparison.
use super::{BODY, DEADLINE, Fact, Unavailable, View};
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::{
    sync::OwnedSemaphorePermit,
    time::{Instant, timeout_at},
};

#[derive(Default)]
pub struct Comparisons {
    matched: AtomicU64,
    different: AtomicU64,
    unavailable: AtomicU64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub matched: u64,
    pub different: u64,
    pub unavailable: u64,
}

impl Comparisons {
    pub fn counts(&self) -> Counts {
        Counts {
            matched: self.matched.load(Ordering::Relaxed),
            different: self.different.load(Ordering::Relaxed),
            unavailable: self.unavailable.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn missed(&self) {
        self.unavailable.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) struct Reader {
    view: Arc<View>,
    _slot: OwnedSemaphorePermit,
    deadline: Instant,
    owner: String,
    now: i64,
}

impl Reader {
    /// Only the trusted caller that authorized the underlying read supplies
    /// the principal and observation time. Neither comes from the worker.
    pub(crate) fn begin(view: &Arc<View>, owner: &str, now: i64) -> Result<Self, Unavailable> {
        if owner.trim().is_empty() || owner.len() > BODY {
            return Err(Unavailable::default());
        }
        Ok(Self {
            _slot: view
                .slots
                .clone()
                .try_acquire_owned()
                .map_err(Unavailable::caused_by)?,
            view: view.clone(),
            owner: owner.to_owned(),
            deadline: Instant::now() + DEADLINE,
            now,
        })
    }

    pub(crate) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub(crate) async fn answer(self, row: Fact) -> Result<Value, Unavailable> {
        if self.expired() || row.owner != self.owner {
            return Err(Unavailable::default());
        }
        timeout_at(self.deadline, async {
            let body = self
                .view
                .contract
                .command(&self.owner, vec![row], self.now)?;
            if self.expired() {
                return Err(Unavailable::default());
            }
            let bytes = self.view.worker.run(&body).await?;
            let answer = self.view.contract.answer(&bytes)?;
            if self.expired() {
                return Err(Unavailable::default());
            }
            Ok(answer)
        })
        .await
        .map_err(Unavailable::caused_by)?
    }

    pub(crate) fn compare(self, row: Fact, expected: Value, counts: Arc<Comparisons>) {
        tokio::spawn(async move {
            match self.answer(row).await {
                Ok(actual) => counts.record(&actual, &expected),
                Err(_) => counts.missed(),
            }
        });
    }
}

impl Comparisons {
    fn record(&self, actual: &Value, expected: &Value) {
        let counter = if same(actual, expected) {
            &self.matched
        } else {
            &self.different
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

fn same(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && b.iter().all(|(k, y)| a.get(k).is_some_and(|x| same(x, y)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
        }
        (Value::Number(a), Value::Number(b)) if b.is_f64() => a
            .as_f64()
            .zip(b.as_f64())
            .is_some_and(|(x, y)| (x - y).abs() <= 1e-9 * y.abs().max(1.0)),
        _ => actual == expected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn view_comparison_preserves_shape_order_and_integer_counts() {
        let tally = Comparisons::default();
        let original = json!({"rows":[0.5,null,2_000_000_000_i64]});
        for trial in [
            json!({"rows":[0.5000000005,null,2_000_000_000_i64]}),
            json!({"rows":[0.500000002,null,2_000_000_000_i64]}),
            json!({"rows":[0.5,null,2_000_000_001_i64]}),
            json!({"rows":[null,0.5,2_000_000_000_i64]}),
            json!({"rows":[0.5,null,2_000_000_000_i64],"extra":false}),
        ] {
            tally.record(&trial, &original);
        }
        tally.missed();
        assert_eq!(
            tally.counts(),
            Counts {
                matched: 1,
                different: 4,
                unavailable: 1
            }
        );
    }
}
