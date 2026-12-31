//! One configured subscription. The page can enable it but cannot rebind it.
use super::super::blocks::portable::{Link, Place, Settings};
use super::*;
use machine_wire::{MachineEvent, ProviderAccountId, translation::PortableTranslationRequest};
use std::collections::BTreeMap;
use tokio::sync::oneshot;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::host) struct Selection {
    account_id: Option<ProviderAccountId>,
    machine_id: String,
    daily_token_budget: Option<u64>,
    model_name: Option<String>,
}

pub(in crate::host) fn selection(cfg: &Config) -> Result<(Selection, &str, &Account)> {
    ensure!(
        cfg.settings_translation.is_none(),
        "choose one translation route"
    );
    let s: Selection = serde_json::from_value(cfg.translation_blocks.clone().unwrap_or_default())?;
    ensure!(
        s.daily_token_budget.is_none_or(|n| n <= 50_000_000)
            && s.model_name
                .as_ref()
                .is_none_or(|s| (1..=128).contains(&s.len())
                    && s.as_bytes()[0].is_ascii_alphanumeric()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b)))
            && !s.machine_id.trim().is_empty()
            && cfg.machines.contains_key(&s.machine_id),
        "invalid translation settings"
    );
    let accounts = || {
        cfg.account
            .iter()
            .map(|a| (cfg.scope.as_str(), a))
            .chain(cfg.accounts.iter().map(|(k, a)| (k.as_str(), a)))
    };
    let mut rows = accounts().filter(|(scope, a)| {
        a.provider == "codex"
            && !a.provider_account_id.is_default()
            && a.one_sign_in.as_deref() == Some(*scope)
            && s.account_id
                .as_ref()
                .map_or(*scope == cfg.scope, |id| id == &a.provider_account_id)
    });
    let Some((scope, a)) = rows.next() else {
        anyhow::bail!("choose a shared Codex account")
    };
    ensure!(
        rows.next().is_none()
            && accounts()
                .any(|(_, p)| p.one_sign_in.as_deref() == Some(scope)
                    && p.place.machine == s.machine_id),
        "ambiguous account or unbound Machine"
    );
    Ok((s, scope, a))
}

struct Dispatch {
    owner: String,
    id: ProviderAccountId,
    machines: Arc<Machines>,
    places: Vec<(Route, bool)>,
    account: Arc<account_vault::Account>,
}

pub(super) fn binding(
    cfg: &Config,
    routes: &BTreeMap<String, Route>,
    machines: Arc<Machines>,
    vault: Option<Arc<account_vault::Vault>>,
) -> Result<Settings> {
    let (s, scope, a) = selection(cfg)?;
    let vault = vault.ok_or_else(|| anyhow::anyhow!("vault unavailable"))?;
    let id = &a.provider_account_id;
    let account = vault
        .existing(id)
        .ok_or_else(|| anyhow::anyhow!("account unavailable"))?;
    let places: Vec<_> = routes
        .values()
        .filter_map(|r| {
            let login = r.login()?;
            (login.stands_for() == Some(scope)
                && login.has_account("codex", id)
                && s.machine_id == r.machine)
                .then(|| (r.clone(), login.translates()))
        })
        .collect();
    let owner = cfg.signin.owner.clone();
    Ok(Settings {
        link: Arc::new(Dispatch {
            owner: owner.clone(),
            id: id.clone(),
            machines,
            places,
            account,
        }),
        owner,
        account_id: id.clone(),
        label: cfg
            .display_names
            .accounts
            .get(scope)
            .cloned()
            .unwrap_or_else(|| scope.into()),
        model_name: s.model_name.unwrap_or_else(|| "gpt-6-luna".into()),
        daily_token_budget: s.daily_token_budget.unwrap_or(500_000),
        vault,
    })
}

impl Link for Dispatch {
    fn places(&self, owner: &str, id: &ProviderAccountId) -> Result<Vec<Place>, &'static str> {
        if owner != self.owner || id != &self.id {
            return Err("account_binding_changed");
        }
        let mut found = Vec::new();
        let mut reason = "portable_usage_machine_unavailable";
        for (r, capable) in &self.places {
            let Some((connection, enrolment)) = self.machines.translation_line(&r.machine) else {
                continue;
            };
            let a = r.account.as_ref().ok_or("account_disabled")?;
            if !a.admitted || !r.guard.valid() {
                return Err("account_disabled");
            }
            if !capable || !r.login().is_some_and(login::Login::installed) {
                reason = "portable_translation_unsupported";
                continue;
            }
            found.push(Place {
                connection: Some(connection),
                machine: r.machine.clone(),
                enrolment,
                plugin_id: a.provider.clone(),
                plugin_version: a.provider_version.clone(),
                generation_digest: a.provider_generation_digest.clone(),
                protocol: machine_wire::MACHINE_PROTOCOL_VERSION,
                refresh_free: true,
            });
        }
        if found.is_empty() {
            return Err(reason);
        }
        Ok(found)
    }

    fn enqueue(
        &self,
        p: &Place,
        id: &str,
        q: &PortableTranslationRequest,
    ) -> Result<oneshot::Receiver<MachineEvent>, &'static str> {
        let (r, _) = self
            .places
            .iter()
            .find(|(r, ok)| *ok && r.machine == p.machine)
            .ok_or("account_binding_changed")?;
        let a = r.account.as_ref().ok_or("account_disabled")?;
        if q.account_id != self.id
            || q.plugin_id != "codex"
            || q.plugin_version != a.provider_version
            || q.generation_digest != a.provider_generation_digest
            || !a.admitted
        {
            return Err("account_binding_changed");
        }
        let authority = r.authority.clone();
        let scope = r.scope.clone();
        let throttled = move || {
            let signal = ac::Signal {
                name: "usageLimitExceeded".into(),
                group: None,
                login: None,
                for_ms: None,
            };
            if authority.signal(&scope, signal).is_err() {
                let _ = authority.hold(&scope, "usageLimitExceeded");
            }
        };
        self.machines
            .translate(p, id, throttled, |link, connection| {
                let login = r.login().ok_or("account_unavailable")?;
                let generation = login.current().ok_or("portable_credentials_required")?;
                if !login.installed() {
                    return Err("portable_translation_unsupported");
                }
                // Presence -> connection -> vault -> authority. Never wait for a reply
                // with any guard held. A changed replica or hold forbids this write.
                Ok(
                    link.translate_blocks(connection, id.into(), q.clone(), |send| {
                        self.account
                            .with_ready("codex", q.auth_generation, || {
                                let seen = self.account.delivery("codex", &r.machine)?.delivery;
                                if seen.enrolment != p.enrolment
                                    || seen.generation != q.auth_generation
                                    || seen.wipe >= q.auth_generation
                                {
                                    return None;
                                }
                                r.authority
                                    .observe_unheld(&r.scope, |state| {
                                        (r.guard.valid()
                                            && state.owner == ac::Owner::New
                                            && state.admitted == Some(true)
                                            && !state.closed
                                            && state.leaving.is_none()
                                            && !state.all_anew
                                            && !state.looping
                                            && !state.brake_unseen
                                            && state.logins.get(&r.machine).is_some_and(|l| {
                                                l.usable && l.generation <= generation
                                            })
                                            && q.expires_at_ms > now() as i64)
                                            .then(send)
                                    })
                                    .ok()??
                            })
                            .ok()?
                    }),
                )
            })
    }
}
