//! The issuer of a test in simulated time, where no real connection can wait.
//! Every check of what it answers stays the real one.
#[cfg(not(debug_assertions))]
compile_error!("signin/simulated is for tests only");

pub use crate::issuer::{Fetch, Fetched};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

static ISSUERS: Mutex<BTreeMap<PathBuf, Arc<Fetch>>> = Mutex::new(BTreeMap::new());

/// Services that keep their sign-ins in `state_dir` ask `fetch` from now on.
pub fn answer(state_dir: &Path, fetch: Fetch) {
    let mut all = ISSUERS.lock().unwrap_or_else(PoisonError::into_inner);
    all.insert(state_dir.into(), Arc::new(fetch));
}

pub(crate) fn issuer(state_dir: &Path) -> Option<Fetch> {
    if !clock::Clock::current().is_simulated() {
        return None;
    }
    let all = ISSUERS.lock().unwrap_or_else(PoisonError::into_inner);
    let fetch = all.get(state_dir)?.clone();
    Some(Box::new(move |request| fetch(request)))
}
