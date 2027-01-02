#![allow(clippy::disallowed_methods)]
use account_authority::{Extra, Policy};
use serde_json::json;
use service::join::{PrivatePlacement, account_policy};

#[test]
fn both_policies_need_explicit_private_settings() -> anyhow::Result<()> {
    for provider in ["codex", "antigravity"] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let host: Policy = serde_json::from_slice(&std::fs::read(
            root.join(format!("host/accounts/{provider}.json")),
        )?)?;
        let plugin: Extra = serde_json::from_slice(&std::fs::read(
            root.join(format!("plugins/{provider}/account.json")),
        )?)?;
        assert!(account_policy(host.clone(), &plugin, None).is_err());
        let place = json!({"machine":"node","network":"network","exit":"exit"});
        for incomplete in [
            json!({"places":[place]}),
            json!({"own_login_allowed":false}),
        ] {
            assert!(serde_json::from_value::<PrivatePlacement>(incomplete).is_err());
        }
        let empty = serde_json::from_value(json!({"places":[],"own_login_allowed":true}))?;
        assert!(account_policy(host.clone(), &plugin, Some(empty)).is_err());
        for allowed in [false, true] {
            let private =
                serde_json::from_value(json!({"places":[place],"own_login_allowed":allowed}))?;
            let effective = account_policy(host.clone(), &plugin, Some(private)).unwrap();
            assert_eq!(effective.own_login_allowed, allowed);
            assert_eq!(effective.places.len(), 1);
            assert_eq!(effective.limits.sessions_at_once, 2);
            assert_eq!(effective.limits.turns_at_once, 2);
            assert_eq!(effective.limits.starts_per_hour, 1000);
            assert_eq!(effective.start_gap_ms, 1);
            assert!(effective.unlisted_signal_holds);
        }
    }
    Ok(())
}
