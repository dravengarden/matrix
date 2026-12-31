use super::{Arc, Config, Machines, Result, Route, holders_on, read};
use crate::account_contract::SettingsSnapshot;
use axum::Router;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::OnceLock};

fn release() -> Result<String> {
    static BUILD: OnceLock<String> = OnceLock::new();
    if let Some(value) = BUILD.get() {
        return Ok(value.clone());
    }
    let mut binary = std::fs::File::open("/proc/self/exe")?;
    let mut hash = Sha256::new();
    std::io::copy(&mut binary, &mut hash)?;
    let build = format!("{} {:x}", env!("CARGO_PKG_VERSION"), hash.finalize());
    Ok(BUILD.get_or_init(|| build).clone())
}

pub(in crate::host::storage) fn routes(
    cfg: &Config,
    routes: &BTreeMap<String, Route>,
    machines: Arc<Machines>,
) -> Router {
    let mut api = Router::new();
    let add = |path: &str, versions: bool| {
        let accounts = routes.clone();
        let machines = machines.clone();
        super::read_with(path, move |headers| {
            // Older readers reject additional fields.
            let extended = versions
                && headers
                    .get(crate::http::READS)
                    .is_some_and(|v| v == "acp_generation");
            let mut rows = machines.inventory(extended);
            for route in accounts.values().filter(|r| r.account.is_some()) {
                if let Some(row) = rows.iter_mut().find(|m| m.machine == route.machine) {
                    row.used += holders_on(route)?.len() as u64;
                }
            }
            Ok(SettingsSnapshot {
                about: versions.then(release).transpose()?,
                capacity: None,
                machines: Some(rows),
                providers: None,
                usage: None,
            })
        })
    };
    // Let the page aggregate only its own authorized, decoded summaries.
    let access = |path: &str| {
        read(path, || {
            Ok(SettingsSnapshot {
                about: Some(env!("CARGO_PKG_VERSION").into()),
                capacity: None,
                machines: None,
                providers: None,
                usage: None,
            })
        })
    };
    if cfg.settings_experiments {
        use crate::{account_contract::ExperimentRegistry, http::Caller};
        use axum::{
            Extension, Json,
            http::{StatusCode, header},
            routing::{get, post},
        };
        let refuse = || async { (StatusCode::CONFLICT, "This Matrix runs no experiments.") };
        api = api
            .route(
                "/v1/settings/experiments",
                get(|Extension(caller): Extension<Caller>| async move {
                    if !matches!(caller, Caller::Person { .. }) {
                        return Err(StatusCode::FORBIDDEN);
                    }
                    Ok((
                        [(header::CACHE_CONTROL, "no-store")],
                        Json(ExperimentRegistry {
                            enabled: false,
                            total: 0,
                        }),
                    ))
                })
                .post(refuse),
            )
            .route("/v1/settings/experiments/{*command}", post(refuse));
    }
    if cfg.settings_evals {
        api = api.merge(access("/v1/settings/evals"));
    }
    if cfg.settings_observability {
        api = api.merge(access("/v1/settings/observability"));
    }
    if cfg.settings_maintenance {
        api = api.merge(add("/v1/settings/maintenance", false));
    }
    if cfg.settings_about {
        api = api.merge(read("/version", || {
            Ok(serde_json::json!({"version": release()?}))
        }));
    }
    if cfg.settings_upgrades {
        api = api.merge(add("/v1/settings/upgrades", true));
    }
    api
}
