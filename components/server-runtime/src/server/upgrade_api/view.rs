//! One host-approved stateless component. No HTTP operation can sign or switch.
use crate::{local_operator, pack_release::Profile, product_auth::ProductPrincipal};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
mod mode;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::Semaphore;

const DESCRIPTOR: &[u8] = include_bytes!(
    "../../../../../actors/upgrade-overview/b2605104855db445654270e06524234acae2e9a109361e3fbc8c20a009dfe44d.json"
);
const SAMPLE: &str = include_str!("../../../../../actors/upgrade-overview/tests/replay.json");
const BUILD: &str = include_str!("../../../../../tools/pack-gate/view-release.sh");

const HOST_FILE: &str = "/etc/matrix/upgrade-view.toml";

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Off,
    Shadow,
    Serve,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Host {
    mode: Mode,
    public_key: PathBuf,
    release_dir: PathBuf,
    workerd: PathBuf,
    floor: u64,
}

impl Host {
    fn checked(self) -> Result<Self> {
        ensure!(
            (1..=9_007_199_254_740_991).contains(&self.floor),
            "invalid release floor"
        );
        ensure!(
            self.public_key.is_absolute()
                && self.release_dir.is_absolute()
                && self.workerd.is_absolute(),
            "expected absolute host paths"
        );
        Ok(self)
    }
}

fn host() -> Result<Option<Host>> {
    local_operator::read_host_toml::<Host>(Path::new(HOST_FILE))?
        .map(Host::checked)
        .transpose()
}

#[cfg(test)]
tokio::task_local! {pub(super) static PROBE: (bool, std::cell::Cell<Option<bool>>,Option<Value>);}
#[cfg(test)]
fn mock_host() -> Host {
    Host {
        mode: Mode::Serve,
        public_key: "/fake/key".into(),
        release_dir: "/fake/releases".into(),
        workerd: "/fake/workerd".into(),
        floor: 1,
    }
}
pub(super) async fn active() -> Result<Option<Host>, &'static str> {
    #[cfg(test)]
    if let Ok(on) = PROBE.try_with(|p| p.0) {
        return Ok(on.then(mock_host));
    }
    tokio::task::spawn_blocking(|| -> Result<_> {
        let selected = host()?.filter(|h| h.mode != Mode::Off);
        ensure!(
            selected.is_none() || local_operator::uid() != 0,
            "unprivileged Controller required"
        );
        Ok(selected)
    })
    .await
    .map_err(|e| unavailable(e.into()))?
    .map_err(unavailable)
}

fn profile(host: Option<Host>) -> Profile {
    let mut profile = Profile {
        component: "upgrade-overview",
        descriptor: DESCRIPTOR,
        sample: SAMPLE,
        root: PathBuf::new(),
        public_key: PathBuf::new(),
        workerd: PathBuf::new(),
        floor: 1,
    };
    if let Some(host) = host {
        profile.root = host.release_dir;
        profile.public_key = host.public_key;
        profile.workerd = host.workerd;
        profile.floor = host.floor;
    }
    profile
}

pub fn view_release(args: &[String]) -> Result<()> {
    match args {
        [action, value, reason] if action == "mode" => mode::change(value, reason),
        [action] if action == "check-worker" => profile(None).check_worker(),
        [action] if action == "sign" => profile(None).sign(BUILD),
        [action, rest @ ..]
            if matches!(
                action.as_str(),
                "init" | "status" | "switch" | "rollback" | "baseline"
            ) =>
        {
            let (generation, reason) = match rest {
                [] if action == "status" => (None, "inspect"),
                [value, reason] if action != "status" => (Some(value.parse()?), reason.as_str()),
                _ => anyhow::bail!("writes require GENERATION REASON"),
            };
            let config = host()?.ok_or_else(|| anyhow::anyhow!("no view host configured"))?;
            println!(
                "{}",
                profile(Some(config)).operate(
                    action,
                    generation,
                    reason,
                    crate::server::managed_calls::release::main_tip
                )?
            );
            Ok(())
        }
        _ => anyhow::bail!(
            "view-release sign | status | mode off|shadow|serve REASON | init|switch|rollback|baseline GENERATION REASON"
        ),
    }
}

static SLOTS: Semaphore = Semaphore::const_new(2);

async fn answer(config: Host, principal: ProductPrincipal, fact: Option<Value>) -> Result<Value> {
    #[cfg(test)]
    if let Ok(Some(reply)) = PROBE.try_with(|p| {
        p.1.set(Some(fact.is_some()));
        p.2.clone()
    }) {
        return super::OverviewSnapshot::public_answer(reply);
    }
    let fact = fact.ok_or_else(|| anyhow::anyhow!("no current inventory"))?;
    let value = tokio::time::timeout(
        Duration::from_secs(10),
        profile(Some(config)).answer(principal, fact),
    )
    .await??;
    super::OverviewSnapshot::public_answer(value)
}

fn unavailable(error: anyhow::Error) -> &'static str {
    // Do not include private data from the worker, request or journal.
    tracing::warn!(
        causes = error.chain().count(),
        "upgrade overview projection unavailable"
    );
    "upgrade overview evidence unavailable"
}

pub(super) fn fallback(value: Value) -> Value {
    let mut value = super::rust_rules(value);
    value["rules"]["fallback"] = Value::Bool(true);
    value
}

pub(super) async fn project(
    config: Host,
    principal: ProductPrincipal,
    fact: Option<Value>,
    original: impl FnOnce() -> Result<Value>,
) -> Result<Value, &'static str> {
    if config.mode == Mode::Serve {
        let Ok(_slot) = SLOTS.try_acquire() else {
            return Err("upgrade view busy");
        };
        return match answer(config, principal, fact).await {
            Ok(answer) => Ok(answer),
            Err(error) => {
                unavailable(error);
                original().map(fallback).map_err(unavailable)
            }
        };
    }
    let rust = original().map_err(unavailable)?;
    // Acquire before retaining any request data in a background task.
    if let Ok(slot) = SLOTS.try_acquire() {
        let expected = rust.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let actual = answer(config, principal, fact).await.map(|mut value| {
                if let Some(fields) = value.as_object_mut() {
                    fields.remove("rules");
                }
                value
            });
            let outcome = match actual {
                Ok(actual) if actual == expected => "match",
                Ok(_) => "different",
                Err(_) => "unavailable",
            };
            tracing::info!(outcome, "upgrade overview comparison");
        });
    } else {
        tracing::info!(outcome = "busy", "upgrade overview comparison");
    }
    Ok(super::rust_rules(rust))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_auth::local_product_principal;
    #[test]
    fn view_release_host_requires_one_complete_policy() -> Result<()> {
        let input = serde_json::json!({
            "mode":"shadow","floor":4,"release_dir":"/release","public_key":"/pin","workerd":"/worker"
        });
        let parse = |v| serde_json::from_value::<Host>(v)?.checked();
        let host = parse(input.clone())?;
        assert!(host.mode == Mode::Shadow);
        let selected = profile(Some(host));
        assert_eq!(selected.root, Path::new("/release"));
        assert_eq!(selected.public_key, Path::new("/pin"));
        assert_eq!(selected.workerd, Path::new("/worker"));
        assert_eq!(selected.floor, 4);
        for (field, invalid) in [
            ("mode", Value::from("yes")),
            ("floor", Value::from(0)),
            ("workerd", Value::from("bin")),
            ("public_key", Value::Null),
            ("release_dir", Value::from("")),
            ("extra", Value::from(true)),
        ] {
            let mut changed = input.clone();
            changed[field] = invalid;
            assert!(parse(changed).is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn view_release_shadow_serves_rust_but_cutover_reports_unavailability() {
        let config = |mode| Host {
            mode,
            public_key: "/fake/key".into(),
            release_dir: "/fake/releases".into(),
            workerd: "/fake/workerd".into(),
            floor: 1,
        };
        let expected = serde_json::json!({"from":"rust"});
        let shadow = project(
            config(Mode::Shadow),
            local_product_principal(),
            None,
            || Ok(expected.clone()),
        )
        .await;
        assert_eq!(shadow, Ok(super::super::rust_rules(expected)));
        let live = project(config(Mode::Serve), local_product_principal(), None, || {
            Ok(serde_json::json!({"from":"rust"}))
        })
        .await;
        assert_eq!(live, Ok(fallback(serde_json::json!({"from":"rust"}))));
        let _occupied = SLOTS.acquire_many(2).await.unwrap();
        let busy = project(
            config(Mode::Serve),
            local_product_principal(),
            Some(Value::Null),
            || panic!("unexpected fallback"),
        )
        .await;
        assert_eq!(busy, Err("upgrade view busy"));
    }
}

#[cfg(test)]
#[tokio::test]
async fn signer_review_5_failed_pack_serves_warning() {
    let result = project(
        mock_host(),
        crate::product_auth::local_product_principal(),
        Some(Value::Null),
        || Ok(serde_json::json!({"built":true})),
    )
    .await
    .unwrap();
    assert_eq!(result["built"], true);
    assert_eq!(result["rules"]["fallback"], true);
}
