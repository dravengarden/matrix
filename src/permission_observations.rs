//! Process-local product permission observations, never credentials or grants.
//! The settings owner ends affected lifetimes at mutation, even with no polling.
//!
//! Switch only with the settings owner (S part 1). Give each owner one registry.
//! Hold the settings lock through observe and through mutate, including loads,
//! removals and bulk edits. Always take settings before the registry. Route
//! every writer through mutate in place of the guard in Hub::with_settings_mut.
//! Publishing a snapshot and reconciling later would miss a role change and
//! reversal between reads. Switch issuers and validators together and keep the
//! live Hub integration tests for all mutation paths.
use crate::admin::{AdminRole, PERMISSIONS_SETTING, PermissionPolicy};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

type Settings = HashMap<String, serde_json::Value>;
const MAX_OBSERVATIONS: usize = 1024;
const MAX_ACCOUNT_BYTES: usize = 64;

struct State {
    account: String,
    role: AdminRole,
    current: AtomicBool,
}

/// Clone shares one observation, not a fresh permission lifetime. No serde or
/// Debug; an account/role tuple cannot reconstruct this private core identity.
#[derive(Clone)]
pub struct ProductPermissionObservation {
    owner: Weak<Mutex<Registry>>,
    state: Arc<State>,
}

impl ProductPermissionObservation {
    pub fn role(&self) -> AdminRole {
        self.state.role
    }

    pub fn current(&self, owner: &Observations, account: &str) -> bool {
        Weak::ptr_eq(&self.owner, &Arc::downgrade(&owner.0))
            && account.len() <= MAX_ACCOUNT_BYTES
            && account.trim().eq_ignore_ascii_case(&self.state.account)
            && self.state.current.load(Ordering::Acquire)
    }
}

#[derive(Default)]
pub(crate) struct Observations(Arc<Mutex<Registry>>);

#[derive(Default)]
struct Registry {
    current: HashMap<String, Weak<State>>,
    // Ended lifetimes still consume capacity until their actual holders drop.
    // Repeated policy changes cannot mint an unbounded retained history.
    retained: Vec<Weak<State>>,
}

impl Registry {
    fn reconcile(&mut self, settings: &Settings) {
        if self.current.is_empty() {
            return;
        }
        let policy = PermissionPolicy::from_setting(settings.get(PERMISSIONS_SETTING));
        self.current.retain(|account, state| {
            let Some(state) = state.upgrade() else {
                return false;
            };
            if policy.role_for(account) != state.role {
                state.current.store(false, Ordering::Release);
                return false;
            }
            true
        });
    }
}

impl Observations {
    pub fn observe(
        &self,
        settings: &Settings,
        account: &str,
    ) -> Option<ProductPermissionObservation> {
        if account.len() > MAX_ACCOUNT_BYTES || account.trim().is_empty() {
            return None;
        }
        let account = account.trim().to_ascii_lowercase();
        let mut observations = self.0.lock();
        let state = if let Some(state) = observations.current.get(&account).and_then(Weak::upgrade)
        {
            state
        } else {
            if observations.retained.len() >= MAX_OBSERVATIONS {
                observations
                    .retained
                    .retain(|state| state.strong_count() > 0);
                observations
                    .current
                    .retain(|_, state| state.strong_count() > 0);
            }
            if observations.retained.len() >= MAX_OBSERVATIONS {
                return None;
            }
            let state = Arc::new(State {
                role: PermissionPolicy::from_setting(settings.get(PERMISSIONS_SETTING))
                    .role_for(&account),
                account: account.clone(),
                current: AtomicBool::new(true),
            });
            observations.current.insert(account, Arc::downgrade(&state));
            observations.retained.push(Arc::downgrade(&state));
            state
        };
        Some(ProductPermissionObservation {
            owner: Arc::downgrade(&self.0),
            state,
        })
    }

    /// End affected lifetimes before returning to the settings writer, even on unwind.
    pub fn mutate<R>(&self, settings: &mut Settings, f: impl FnOnce(&mut Settings) -> R) -> R {
        struct Mutation<'a> {
            owner: &'a Observations,
            settings: &'a mut Settings,
        }
        impl Drop for Mutation<'_> {
            fn drop(&mut self) {
                self.owner.0.lock().reconcile(self.settings);
            }
        }
        let mutation = Mutation {
            owner: self,
            settings,
        };
        f(mutation.settings)
    }
}

#[cfg(test)]
mod tests;
