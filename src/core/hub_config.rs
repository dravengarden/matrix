//! Agent configuration options per session: the advertised options, persisted preferences, in-flight overlays and their broadcast.

use super::rule_inputs::rule_now;
use super::*;
use crate::matrix_session_rules::configuration::{
    self, Command, Configuration, DormantChoices, Pending, Release, Selection, current_value,
    set_current_value,
};
use crate::matrix_session_rules::{Now, Rules};

/// Display/outbound policy filter applied to projected session `configOptions`
/// without mutating the underlying agent snapshot stored in Hub/Store.
pub type ConfigOptionFilter = Arc<dyn Fn(&SessionMeta, &mut serde_json::Value) + Send + Sync>;

fn projected_config_options(
    provider: &str,
    behavior: Option<&cowboy_provider_sdk::ProviderBehaviorContract>,
    preferences: &serde_json::Value,
    options: Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    let configuration = configuration_behavior(provider, behavior);
    crate::managed_config::projected_options(&configuration, preferences, options)
}

fn release(meta: &SessionMeta) -> Release {
    Release {
        digest: meta.provider_generation_digest.clone(),
        login: meta.provider_auth_generation,
    }
}

fn reported_by_current(session: &Session) -> bool {
    session.config_previews.reported_by.as_ref() == Some(&release(&session.meta))
}

fn display_config_options(session: &Session) -> Option<serde_json::Value> {
    let dormant = session.meta.status == Status::Exited && !session.in_flight;
    session.config_previews.displayed(
        session.config_options.as_ref(),
        &session.config_preferences,
        dormant.then(|| release(&session.meta)).as_ref(),
    )
}

/// What the Controller treats as the session's options: the agent's last
/// snapshot, else the signed preview. Never includes dormant display choices.
fn stored_config_options(session: &Session) -> Option<serde_json::Value> {
    session
        .config_previews
        .stored(session.config_options.as_ref(), &session.config_preferences)
}

/// The unanswered selections in the rules' terms. The Hub times them on its
/// monotonic clock, so a step of the wall clock never expires one.
fn pending_selections(
    in_flight: Option<&InFlightConfig>,
    now: Now,
) -> std::collections::BTreeMap<String, Pending> {
    in_flight
        .into_iter()
        .flatten()
        .map(|(id, (value, set_at))| {
            // Rounded up, so a selection is never kept past its deadline.
            let age_ms = set_at.elapsed().as_nanos().div_ceil(1_000_000);
            let age_ms = i64::try_from(age_ms).unwrap_or(i64::MAX);
            let pending = Pending {
                value: value.clone(),
                selected_at: Now::from_unix_ms(now.unix_ms().saturating_sub(age_ms)),
            };
            (id.clone(), pending)
        })
        .collect()
}

impl Hub {
    /// Install a display/outbound filter for session `configOptions` (e.g.
    /// hiding Antigravity Orchestrator models when a session lacks M2 release
    /// or acceptance grant). Cloned before acquiring `sessions` so lock order
    /// stays acyclic.
    pub fn set_config_option_filter(&self, filter: ConfigOptionFilter) {
        *self.inner.config_option_filter.lock() = Some(filter);
    }

    fn apply_config_option_filter(
        filter: Option<&ConfigOptionFilter>,
        meta: &SessionMeta,
        options: &mut serde_json::Value,
    ) {
        if let Some(filter) = filter {
            filter(meta, options);
        }
    }

    /// Rebroadcast filtered `configOptions` for one session (e.g. after a
    /// dormant Provider release re-pin).
    pub fn rebroadcast_config_options(&self, session_id: &str) {
        if let Some(options) = self.config_options(session_id) {
            self.fanout(Outbound::ConfigOptions {
                session_id: session_id.to_owned(),
                options,
            });
        }
    }

    /// Rebroadcast filtered `configOptions` for every session of `provider`
    /// that currently holds options (e.g. after a live service-config grant
    /// change).
    pub fn rebroadcast_config_options_for_provider(&self, provider: &str) {
        let filter = self.inner.config_option_filter.lock().clone();
        let updates: Vec<(String, SessionMeta, serde_json::Value)> = {
            let sessions = self.inner.sessions.lock();
            sessions
                .values()
                .filter(|session| session.meta.provider == provider)
                .filter_map(|session| {
                    let options = projected_config_options(
                        &session.meta.provider,
                        session.meta.provider_behavior.as_ref(),
                        &session.config_preferences,
                        display_config_options(session),
                    )?;
                    Some((session.meta.id.clone(), session.meta.clone(), options))
                })
                .collect()
        };
        for (session_id, meta, mut options) in updates {
            Self::apply_config_option_filter(filter.as_ref(), &meta, &mut options);
            self.fanout(Outbound::ConfigOptions {
                session_id,
                options,
            });
        }
    }

    /// Automatic supervision must wait for native preset acknowledgement.
    pub fn config_changes_pending(&self, session_id: &str) -> bool {
        self.inner.config_in_flight.lock().contains_key(session_id)
    }

    /// Whether a specific config option (such as `mode` or `permission_mode`)
    /// has an unconfirmed in-flight change overlay.
    #[must_use]
    pub fn config_option_change_pending(&self, session_id: &str, config_id: &str) -> bool {
        self.inner
            .config_in_flight
            .lock()
            .get(session_id)
            .is_some_and(|pending| pending.contains_key(config_id))
    }
    /// Snapshot the captured config options for one session — used by the
    /// WS connect handler to replay the agent's last-seen `configOptions`
    /// to a freshly-connected client (so its composer dropdowns hydrate
    /// without waiting for the next `config_option_update`).
    #[must_use]
    pub fn config_options(&self, session_id: &str) -> Option<serde_json::Value> {
        let filter = self.inner.config_option_filter.lock().clone();
        let projected = {
            let sessions = self.inner.sessions.lock();
            sessions.get(session_id).and_then(|session| {
                let options = projected_config_options(
                    &session.meta.provider,
                    session.meta.provider_behavior.as_ref(),
                    &session.config_preferences,
                    display_config_options(session),
                )?;
                Some((session.meta.clone(), options))
            })
        };
        projected.map(|(meta, mut options)| {
            Self::apply_config_option_filter(filter.as_ref(), &meta, &mut options);
            options
        })
    }

    /// Supply a preview without allocating a worker or claiming an ACP reply.
    pub fn set_initial_config_options(&self, expected: &SessionMeta, options: serde_json::Value) {
        let mut sessions = self.inner.sessions.lock();
        if let Some(session) = sessions.get_mut(&expected.id)
            && session.meta.provider == expected.provider
            && session.meta.provider_account_id == expected.provider_account_id
            && session.meta.provider_generation_digest == expected.provider_generation_digest
            && session.meta.provider_version == expected.provider_version
            && session.meta.provider_auth_generation == expected.provider_auth_generation
            && session.meta.machine_id == expected.machine_id
            && session.meta.owner_user_id == expected.owner_user_id
            && session.config_options.is_none()
        {
            session.config_previews.initial = Some(options);
        }
    }

    /// Offer an exited session choices its pinned Provider generation has
    /// but its snapshot lacks: a session moved to another generation while
    /// exited keeps the snapshot its previous generation reported until a
    /// worker starts. The choices are display-only: never persisted, never
    /// part of [`Self::persisted_config_options`] (and so never replayed as a
    /// capability), shown only while the session stays exited on the same
    /// generation and login, and dropped by the next agent snapshot. A user's
    /// selection among them is an ordinary preference, which the next worker
    /// validates against its own report. Returns whether the display changed.
    pub fn set_dormant_config_choices(
        &self,
        expected: &SessionMeta,
        snapshot: &serde_json::Value,
        choices: std::collections::BTreeMap<String, Vec<serde_json::Value>>,
    ) -> bool {
        let filter = self.inner.config_option_filter.lock().clone();
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(&expected.id) else {
            return false;
        };
        // The choices were derived from `snapshot`; a worker report that
        // replaced it in the meantime is newer than them.
        if session.meta.status != Status::Exited
            || session.in_flight
            || session.config_options.as_ref() != Some(snapshot)
            || session.meta.provider != expected.provider
            || session.meta.provider_account_id != expected.provider_account_id
            || session.meta.provider_version != expected.provider_version
            || session.meta.provider_generation_digest != expected.provider_generation_digest
            || session.meta.provider_auth_generation != expected.provider_auth_generation
            || session.meta.machine_id != expected.machine_id
            || session.meta.owner_user_id != expected.owner_user_id
        {
            return false;
        }
        let before = display_config_options(session);
        // Every completed lookup replaces the previous one, an empty one too.
        session.config_previews.dormant = (!choices.is_empty() && !reported_by_current(session))
            .then(|| DormantChoices {
                release: release(&session.meta),
                choices,
            });
        let after = display_config_options(session);
        if before == after {
            return false;
        }
        // Publish under the session lock so a worker snapshot that replaces
        // this one is always broadcast after it.
        if let Some(mut options) = projected_config_options(
            &session.meta.provider,
            session.meta.provider_behavior.as_ref(),
            &session.config_preferences,
            after,
        ) {
            Self::apply_config_option_filter(filter.as_ref(), &session.meta, &mut options);
            self.fanout(Outbound::ConfigOptions {
                session_id: expected.id.clone(),
                options,
            });
        }
        true
    }

    /// Whether this Controller saw `meta`'s exact generation and login report
    /// the session's current snapshot; such a snapshot needs no dormant
    /// choices. `None` after a restart, when the producer is unknown.
    #[must_use]
    pub fn config_reported_by_current(&self, meta: &SessionMeta) -> Option<bool> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(&meta.id)?;
        session
            .config_previews
            .reported_by
            .as_ref()
            .map(|_| reported_by_current(session))
    }

    /// Model choices reported by live workers (Running or Busy) of sessions on
    /// `meta`'s exact, nonempty Provider release, Machine, owner, account and
    /// login, excluding managed children. Read under one lock with each
    /// session's identity, so a reload cannot pair one release's identity with
    /// another's options. `None` when no such worker has reported options.
    #[must_use]
    pub fn live_config_peers(&self, meta: &SessionMeta) -> Option<Vec<serde_json::Value>> {
        if meta.provider_version.is_empty() || meta.provider_generation_digest.is_empty() {
            return None;
        }
        let sessions = self.inner.sessions.lock();
        let peers = sessions
            .values()
            .filter(|peer| {
                let p = &peer.meta;
                p.id != meta.id
                    && matches!(p.status, Status::Running | Status::Busy)
                    && p.execution_binding
                        .as_ref()
                        .is_none_or(|binding| binding.managed().is_none())
                    && p.provider == meta.provider
                    && p.provider_account_id == meta.provider_account_id
                    && p.provider_auth_generation == meta.provider_auth_generation
                    && p.provider_version == meta.provider_version
                    && p.provider_generation_digest == meta.provider_generation_digest
                    && p.machine_id == meta.machine_id
                    && p.owner_user_id == meta.owner_user_id
                    && reported_by_current(peer)
            })
            .filter_map(|peer| peer.config_options.clone())
            .collect::<Vec<_>>();
        (!peers.is_empty()).then_some(peers)
    }

    /// The options as the agent reported them, without dormant display
    /// choices: for views not scoped to the session's owner.
    #[must_use]
    pub fn reported_config_options(&self, session_id: &str) -> Option<serde_json::Value> {
        let filter = self.inner.config_option_filter.lock().clone();
        let projected = {
            let sessions = self.inner.sessions.lock();
            sessions.get(session_id).and_then(|session| {
                let options = projected_config_options(
                    &session.meta.provider,
                    session.meta.provider_behavior.as_ref(),
                    &session.config_preferences,
                    stored_config_options(session),
                )?;
                Some((session.meta.clone(), options))
            })
        };
        projected.map(|(meta, mut options)| {
            Self::apply_config_option_filter(filter.as_ref(), &meta, &mut options);
            options
        })
    }

    /// Return only the last agent-backed options snapshot. Unlike
    /// [`Self::config_options`], this does not synthesize host-owned controls
    /// when the agent has not advertised any options yet.
    pub fn persisted_config_options(&self, session_id: &str) -> Option<serde_json::Value> {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .and_then(|session| session.config_options.clone())
    }

    /// Return the durable values selected for a session. The returned object is
    /// safe to pass across the Machine boundary because it contains only ACP
    /// option ids and scalar values, never provider credentials.
    #[must_use]
    pub fn config_preferences(&self, session_id: &str) -> Option<serde_json::Value> {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .map(|session| session.config_preferences.clone())
    }

    /// The value one config option holds now: the durable selection, else the
    /// agent's last advertised current value.
    #[must_use]
    pub fn current_config_value(
        &self,
        session_id: &str,
        config_id: &str,
    ) -> Option<serde_json::Value> {
        let sessions = self.inner.sessions.lock();
        let session = sessions.get(session_id)?;
        if let Some(selected) = session.config_preferences.get(config_id) {
            return Some(selected.clone());
        }
        session
            .config_options
            .as_ref()
            .and_then(|options| configuration::find(options, config_id))
            .and_then(current_value)
            .cloned()
    }

    /// Record one user-selected config value and immediately fan out the
    /// optimistic selection. The agent's later authoritative option snapshot
    /// will correct it if the provider normalizes or rejects the value.
    /// Copy verified owner `deepseek_cache_protection` consent from `source_id`
    /// onto `target_id` when both support `CacheProtectionV1`. Legacy/unverified
    /// values are never promoted into owner consent. The source is in the Hub `from`.
    pub fn inherit_cache_protection_consent(&self, from: &Self, source_id: &str, target_id: &str) {
        let consent = from
            .config_preferences(source_id)
            .and_then(|prefs| crate::managed_config::effective_cache_protection_consent(&prefs));
        let Some(enabled) = consent else {
            return;
        };
        let target_supports = self.session_info(target_id).is_some_and(|info| {
            let configuration =
                configuration_behavior(&info.meta.provider, info.meta.provider_behavior.as_ref());
            crate::deepseek_cache::supported_behavior(&configuration)
        });
        if target_supports {
            let _ = self.set_owner_config_preference(
                target_id,
                crate::managed_config::CACHE_PROTECTION_ID.to_owned(),
                serde_json::Value::Bool(enabled),
                true,
            );
        }
    }

    /// Write a session config preference without granting paid keepalive
    /// owner consent. Enabling `deepseek_cache_protection` requires
    /// [`Self::set_owner_config_preference`] with `owner_authorized = true`.
    pub fn set_config_preference(
        &self,
        session_id: &str,
        config_id: String,
        value: serde_json::Value,
    ) -> Result<(), String> {
        self.set_owner_config_preference(session_id, config_id, value, false)
    }

    /// A choice, as the rules of the configuration take it.
    #[must_use]
    pub fn selection(config_id: &str, value: &serde_json::Value, by_owner: bool) -> Selection {
        Selection {
            id: config_id.to_owned(),
            value: value.clone(),
            reserved: crate::managed_config::is_internal_preference_key(config_id),
            billable: config_id == crate::managed_config::CACHE_PROTECTION_ID,
            by_owner,
        }
    }

    /// Write a session config preference with explicit caller authorization for
    /// billable opt-in controls (`deepseek_cache_protection`).
    pub fn set_owner_config_preference(
        &self,
        session_id: &str,
        config_id: String,
        value: serde_json::Value,
        owner_authorized: bool,
    ) -> Result<(), String> {
        let selection = Self::selection(&config_id, &value, owner_authorized);
        // Before the lookup, so a bad selection is reported as such.
        selection.check().map_err(|refusal| refusal.to_string())?;
        let filter = self.inner.config_option_filter.lock().clone();
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return Err(format!("unknown session {session_id:?}"));
            };
            let of_actor = self.actor_chose(session, &config_id, &value)?;
            let mut in_flight = self.inner.config_in_flight.lock();
            let now = rule_now();
            let state = configuration::State {
                preferences: session.config_preferences.clone(),
                pending: pending_selections(in_flight.get(session_id), now),
            };
            let outcome = Configuration::decide(&state, Command::Select(selection), now)
                .map_err(|refusal| refusal.to_string())?;
            session.config_preferences = outcome.state.preferences;
            if owner_authorized && let Some(prefs) = session.config_preferences.as_object_mut() {
                crate::managed_config::record_owner_preference(prefs, &config_id);
            }
            in_flight.entry(session_id.to_owned()).or_default().insert(
                config_id.clone(),
                (value.clone(), std::time::Instant::now()),
            );
            drop(in_flight);
            let project = |options| {
                let mut options = projected_config_options(
                    &session.meta.provider,
                    session.meta.provider_behavior.as_ref(),
                    &session.config_preferences,
                    options,
                );
                options.as_mut().and_then(|options| {
                    set_current_value(options, &config_id, &value).then(|| options.clone())
                })
            };
            // Persist what the agent reported, never dormant display choices.
            let stored = project(stored_config_options(session));
            let options = project(display_config_options(session));
            if let Some(stored) = stored
                && session.config_options.is_some()
            {
                session.config_options = Some(stored);
            }
            // Enqueue the writes, then publish, under the session lock: a
            // racing selection is then both stored and broadcast after this
            // one, and a worker snapshot replacing either (or a dormant
            // overlay) is broadcast after it.
            if let Some(tx) = self.inner.store_tx.as_ref() {
                if !of_actor {
                    let _ = tx.send(StoreWrite::UpdateConfigPreferences {
                        session_id: session_id.to_owned(),
                        preferences: session.config_preferences.clone(),
                    });
                }
                if options.is_some()
                    && let Some(stored) = session.config_options.clone()
                {
                    let _ = tx.send(StoreWrite::UpdateConfigOptions {
                        session_id: session_id.to_owned(),
                        options: stored,
                    });
                }
            }
            if let Some(mut options) = options {
                Self::apply_config_option_filter(filter.as_ref(), &session.meta, &mut options);
                self.fanout(Outbound::ConfigOptions {
                    session_id: session_id.to_owned(),
                    options,
                });
            }
        }
        Ok(())
    }

    /// Keep client-set values the agent has not answered yet in an agent
    /// snapshot, and forget those it settles. [`Configuration`] decides which.
    pub(super) fn overlay_config_in_flight(
        &self,
        session_id: &str,
        options: serde_json::Value,
    ) -> serde_json::Value {
        let mut in_flight = self.inner.config_in_flight.lock();
        let Some(waiting) = in_flight.get_mut(session_id) else {
            return options;
        };
        let now = rule_now();
        let state = configuration::State {
            preferences: serde_json::Value::Null,
            pending: pending_selections(Some(waiting), now),
        };
        let outcome = Configuration::decide(&state, Command::Report { options }, now)
            .expect("a report is never refused");
        waiting.retain(|id, _| outcome.state.pending.contains_key(id));
        if waiting.is_empty() {
            in_flight.remove(session_id);
        }
        outcome
            .events
            .into_iter()
            .find_map(|event| match event {
                configuration::Event::Shown { options } => Some(options),
                _ => None,
            })
            .expect("a report shows its options")
    }

    /// Store the latest agent-advertised config options for a session and
    /// fan them out to every client. Called from acp.rs when the upstream
    /// emits a `config_option_update` notification, and from the
    /// `SetConfigOption` reply path (the agent's authoritative response
    /// refreshes the same array).
    pub fn set_config_options(&self, session_id: &str, options: serde_json::Value) {
        let filter = self.inner.config_option_filter.lock().clone();
        let (meta, mut fanout_options, stored_options, corrected_preferences) = {
            let mut sessions = self.inner.sessions.lock();
            let Some(s) = sessions.get_mut(session_id) else {
                return;
            };
            let raw_options = options;
            let mut options = projected_config_options(
                &s.meta.provider,
                s.meta.provider_behavior.as_ref(),
                &s.config_preferences,
                Some(raw_options.clone()),
            )
            .expect("agent config options remain present after projection");
            let before = s.config_preferences.clone();
            let corrected = reconcile_config_preferences(Some(&options), &mut s.config_preferences);
            if corrected {
                options = projected_config_options(
                    &s.meta.provider,
                    s.meta.provider_behavior.as_ref(),
                    &s.config_preferences,
                    Some(raw_options),
                )
                .expect("agent config options remain present after projection");
            }
            options = self.overlay_config_in_flight(session_id, options);
            s.config_options = Some(options.clone());
            s.config_previews.dormant = None;
            // An exited session's report is a replay of a past worker, which
            // may have run an earlier generation than the one now pinned.
            s.config_previews.reported_by =
                (s.meta.status != Status::Exited).then(|| release(&s.meta));
            let corrected =
                corrected && !self.actor_corrects(session_id, &before, &s.config_preferences);
            (
                s.meta.clone(),
                options.clone(),
                options,
                corrected.then(|| s.config_preferences.clone()),
            )
        };
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let _ = tx.send(StoreWrite::UpdateConfigOptions {
                session_id: session_id.to_owned(),
                options: stored_options,
            });
            if let Some(preferences) = corrected_preferences {
                let _ = tx.send(StoreWrite::UpdateConfigPreferences {
                    session_id: session_id.to_owned(),
                    preferences,
                });
            }
        }
        Self::apply_config_option_filter(filter.as_ref(), &meta, &mut fanout_options);
        self.fanout(Outbound::ConfigOptions {
            session_id: session_id.to_owned(),
            options: fanout_options,
        });
    }
}
