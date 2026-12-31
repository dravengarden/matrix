//! Reserve on receipt, before spawning. The snapshot lock alone starts too
//! late: a close can otherwise confirm "absent" during source validation.
use std::sync::Mutex;

static BUSY: Mutex<std::collections::BTreeSet<String>> =
    Mutex::new(std::collections::BTreeSet::new());

pub(crate) struct Reservation(String);

pub(crate) fn reserve(child: &str) -> Option<Reservation> {
    BUSY.lock()
        .ok()?
        .insert(child.to_owned())
        .then(|| Reservation(child.to_owned()))
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Ok(mut busy) = BUSY.lock() {
            busy.remove(&self.0);
        }
    }
}

#[test]
fn image_cleanup_cannot_overtake_queued_preparation() {
    let preparing = reserve("child").unwrap();
    assert!(reserve("child").is_none());
    assert!(reserve("other").is_some());
    drop(preparing);
    assert!(reserve("child").is_some());
}
