//! One host-approved stateless component. No HTTP operation can sign or switch.
use crate::{
    config::{
        self, Config,
        schema::{UPGRADE_VIEW_FLOOR, UPGRADE_VIEW_MODE, UPGRADE_VIEW_ROOT},
    },
    pack_release::Profile,
    product_auth::ProductPrincipal,
};
use anyhow::Result;
use serde_json::Value;
use std::{path::Path, sync::Arc, time::Duration};
use tokio::sync::Semaphore;

const DESCRIPTOR: &[u8] = include_bytes!(
    "../../../../../actors/upgrade-overview/b2605104855db445654270e06524234acae2e9a109361e3fbc8c20a009dfe44d.json"
);
const SAMPLE: &str = include_str!("../../../../../actors/upgrade-overview/tests/replay.json");
const BUILD: &str = include_str!("../../../../../tools/pack-gate/view-release.sh");

fn profile(config: &Config) -> Profile {
    Profile {
        component: "upgrade-overview",
        descriptor: DESCRIPTOR,
        sample: SAMPLE,
        root: config.get(&UPGRADE_VIEW_ROOT).into(),
        floor: config.get(&UPGRADE_VIEW_FLOOR) as u64,
    }
}

pub fn view_release(args: &[String]) -> Result<()> {
    match args {
        [action, number, approved] if action == "build" => profile(&Config::defaults(
            config::Scope::Service,
        ))
        .build(BUILD, number.parse()?, approved),
        [action, file, rest @ ..]
            if matches!(
                action.as_str(),
                "init" | "status" | "switch" | "rollback" | "baseline"
            ) =>
        {
            let generation = match rest {
                [] if action == "status" => None,
                [value] if action != "status" => Some(value.parse()?),
                _ => anyhow::bail!("pass the expected selection generation for a write only"),
            };
            let config = config::load(config::Scope::Service, Path::new(file))?;
            println!("{}", profile(&config).operate(action, generation)?);
            Ok(())
        }
        _ => anyhow::bail!(
            "view-release build NUMBER APPROVED_COMMIT | status SERVICE | init|switch|rollback|baseline SERVICE GENERATION"
        ),
    }
}

pub(super) fn enabled(config: &Config) -> bool {
    config.get(&UPGRADE_VIEW_MODE) != "off"
}

static SLOTS: Semaphore = Semaphore::const_new(2);

async fn answer(
    config: Arc<Config>,
    principal: ProductPrincipal,
    fact: Option<Value>,
) -> Result<Value> {
    let fact = fact.ok_or_else(|| anyhow::anyhow!("no current inventory"))?;
    let value = tokio::time::timeout(
        Duration::from_secs(10),
        profile(&config).answer(principal, fact),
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

pub(super) async fn project(
    config: Arc<Config>,
    principal: ProductPrincipal,
    fact: Option<Value>,
    original: impl FnOnce() -> Result<Value>,
) -> Result<Value, &'static str> {
    if config.get(&UPGRADE_VIEW_MODE) == "serve" {
        let Ok(_slot) = SLOTS.try_acquire() else {
            return Err("upgrade overview readers busy");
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
                Ok(actual) if actual == expected => "match",
                Ok(_) => "different",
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
    #[tokio::test]
    async fn view_release_shadow_serves_rust_but_cutover_reports_unavailability() {
        let config = |mode: &str| {
            Arc::new(
                config::check_text(
                    config::Scope::Service,
                    &format!("schema = 1\n[views]\nupgrade_mode = \"{mode}\"\n"),
                    None,
                )
                .config
                .unwrap(),
            )
        };
        assert!(!enabled(&config("off")));
        let expected = serde_json::json!({"from":"rust"});
        let shadow = project(config("shadow"), local_product_principal(), None, || {
            Ok(expected.clone())
        })
        .await;
        assert_eq!(shadow, Ok(expected));
        let live = project(config("serve"), local_product_principal(), None, || {
            panic!("unexpected fallback")
        })
        .await;
        assert_eq!(live, Err("upgrade overview evidence unavailable"));
        let _occupied = SLOTS.acquire_many(2).await.unwrap();
        let busy = project(
            config("serve"),
            local_product_principal(),
            Some(Value::Null),
            || panic!("unexpected fallback"),
        )
        .await;
        assert_eq!(busy, Err("upgrade overview readers busy"));
    }
}
