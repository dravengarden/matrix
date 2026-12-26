//! One host-approved stateless component. No HTTP operation can sign or switch.
use crate::{local_operator, pack_release::Profile, product_auth::ProductPrincipal};
use anyhow::{Result, ensure};
use serde::Deserialize;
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

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Off,
    Shadow,
    Serve,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Host {
    mode: Mode,
    public_key: PathBuf,
    release_dir: PathBuf,
    workerd: PathBuf,
    floor: u64,
    remote: Option<String>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct Observation {
    mode: Mode,
    key_digest: Option<String>,
    floor: Option<u64>,
}

impl Observation {
    fn changed(self, last: &mut Option<Self>) -> bool {
        if last.as_ref() == Some(&self) {
            return false;
        }
        *last = Some(self);
        true
    }
}

fn observe(config: Option<&Host>) {
    static LAST: parking_lot::Mutex<Option<Observation>> = parking_lot::Mutex::new(None);
    let key_digest = config.and_then(|h| {
        local_operator::require_root_path(&h.public_key).ok()?;
        if !h.public_key.is_file() {
            return None;
        }
        std::fs::read(&h.public_key)
            .ok()
            .map(|bytes| crate::digest::hex_sha256(&bytes))
    });
    let observation = Observation {
        mode: config.map_or(Mode::Off, |h| h.mode),
        key_digest,
        floor: config.map(|h| h.floor),
    };
    let mut last = LAST.lock();
    if observation.changed(&mut last) {
        tracing::info!(policy=?*last,"upgrade view policy changed");
    }
}

pub(super) async fn active() -> Result<Option<Host>, &'static str> {
    tokio::task::spawn_blocking(|| -> Result<_> {
        let config = host()?;
        observe(config.as_ref());
        let selected = config.filter(|h| h.mode != Mode::Off);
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
        remote: None,
    };
    if let Some(host) = host {
        profile.root = host.release_dir;
        profile.public_key = host.public_key;
        profile.workerd = host.workerd;
        profile.floor = host.floor;
        profile.remote = host.remote;
    }
    profile
}

pub fn view_release(args: &[String]) -> Result<()> {
    match args {
        [action] if action == "check-worker" => profile(None).check_worker(),
        [action] if action == "sign" => profile(None).sign(BUILD),
        [action, rest @ ..]
            if matches!(
                action.as_str(),
                "init" | "status" | "switch" | "rollback" | "baseline"
            ) =>
        {
            let config = host()
                .and_then(|value| value.ok_or_else(|| anyhow::anyhow!("no view host configured")))
                .inspect_err(|_| {
                    crate::pack_release::journal_line(&serde_json::json!({
                        "action":action,"phase":"refused","reason":"host_unavailable",
                        "time_ms":chrono::Utc::now().timestamp_millis(),"persisted":false
                    }));
                })?;
            println!("{}", profile(Some(config)).operate(action, rest)?);
            Ok(())
        }
        _ => anyhow::bail!("view-release sign | status | init|switch|rollback|baseline GENERATION"),
    }
}

static SLOTS: Semaphore = Semaphore::const_new(2);

async fn answer(config: Host, principal: ProductPrincipal, fact: Option<Value>) -> Result<Value> {
    let fact = fact.ok_or_else(|| anyhow::anyhow!("no current inventory"))?;
    let value = tokio::time::timeout(
        Duration::from_secs(10),
        profile(Some(config)).answer(principal, fact.clone()),
    )
    .await??;
    super::OverviewSnapshot::check_view_references(&fact, &value)?;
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
        return answer(config, principal, fact).await.map_err(unavailable);
    }
    let rust = original().map_err(unavailable)?;
    // Acquire before retaining any request data in a background task.
    if let Ok(slot) = SLOTS.try_acquire() {
        let expected = rust.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let outcome = match answer(config, principal, fact).await {
                Ok(mut actual) => {
                    if let Some(obj) = actual.as_object_mut() {
                        obj.remove("rules");
                    }
                    if actual == expected {
                        "match"
                    } else {
                        "different"
                    }
                }
                Err(_) => "unavailable",
            };
            tracing::info!(outcome, "upgrade overview comparison");
        });
    } else {
        tracing::info!(outcome = "busy", "upgrade overview comparison");
    }
    Ok(rust)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::product_auth::local_product_principal;
    #[test]
    fn view_release_logs_only_changed_policy() {
        let mut last = None;
        let mut observed = Observation {
            mode: Mode::Off,
            key_digest: None,
            floor: None,
        };
        assert!(observed.clone().changed(&mut last));
        assert!(!observed.clone().changed(&mut last));
        observed.mode = Mode::Shadow;
        assert!(observed.clone().changed(&mut last));
        observed.key_digest = Some("digest".into());
        assert!(observed.clone().changed(&mut last));
        observed.floor = Some(2);
        assert!(observed.changed(&mut last));
    }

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
            remote: None,
        };
        let expected = serde_json::json!({"from":"rust"});
        let shadow = project(
            config(Mode::Shadow),
            local_product_principal(),
            None,
            || Ok(expected.clone()),
        )
        .await;
        assert_eq!(shadow, Ok(expected));
        let live = project(config(Mode::Serve), local_product_principal(), None, || {
            panic!("unexpected fallback")
        })
        .await;
        assert_eq!(live, Err("upgrade overview evidence unavailable"));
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
