//! Matrix Pi Gemini access-token renewals within one sign-in.
//!
//! Pi renews its short-lived Google access token in place. The refresh token
//! and the `DPoP` key it is bound to never change, so every Machine renews from
//! the vault generation it already holds and a renewal carries nothing worth
//! promoting. Offering it anyway was refused for missing identity evidence and
//! retried several times a second on every Machine.
use base64::Engine as _;
use serde_json::{Map, Value};

use super::PortableCredentialBundle;

const PORTABLE_SCHEMA: &str = "pi-google-ai-ultra-v1";
const AUTH_BUNDLE_KEY: &str = "auth_json";
const PI_PROVIDER: &str = "google-ai-ultra";
/// Fields a renewal may rewrite, add or drop.
const RENEWAL_FIELDS: [&str; 3] = ["access", "expires", "dpopNonce"];

/// The document without its renewable fields, or `None` unless it holds a
/// usable sign-in: a renewable credential with its bound key.
fn sign_in(bundle: &PortableCredentialBundle) -> Option<Map<String, Value>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(bundle.values.get(AUTH_BUNDLE_KEY)?)
        .ok()?;
    let Value::Object(mut document) = serde_json::from_slice(&bytes).ok()? else {
        return None;
    };
    let credential = document.get_mut(PI_PROVIDER)?.as_object_mut()?;
    credential
        .get("refresh")?
        .as_str()
        .filter(|refresh| !refresh.is_empty())?;
    credential
        .get("dpopKey")?
        .as_object()
        .filter(|key| !key.is_empty())?;
    credential.retain(|field, _| !RENEWAL_FIELDS.contains(&field.as_str()));
    Some(document)
}

/// Whether `incoming` is the same sign-in as `current` with at most a renewed
/// access token. Anything unreadable or otherwise different is not.
pub(super) fn is_access_renewal(
    current: &PortableCredentialBundle,
    incoming: &PortableCredentialBundle,
) -> bool {
    current.portable_schema == PORTABLE_SCHEMA
        && incoming.portable_schema == PORTABLE_SCHEMA
        && current.method_id == incoming.method_id
        && current.values.keys().eq(incoming.values.keys())
        && current
            .values
            .iter()
            .all(|(key, value)| key == AUTH_BUNDLE_KEY || incoming.values[key] == *value)
        && sign_in(current).is_some_and(|current| sign_in(incoming) == Some(current))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn bundle(document: &Value) -> PortableCredentialBundle {
        PortableCredentialBundle {
            portable_schema: PORTABLE_SCHEMA.into(),
            method_id: "google-ai-ultra".into(),
            values: BTreeMap::from([(
                AUTH_BUNDLE_KEY.into(),
                base64::engine::general_purpose::STANDARD.encode(document.to_string()),
            )]),
        }
    }

    fn credential(refresh: &str, key: &str, access: &str) -> Value {
        serde_json::json!({"google-ai-ultra": {
            "type": "oauth", "refresh": refresh, "dpopKey": {"d": key},
            "access": access, "expires": 1_800_000_000_000_i64,
        }})
    }

    #[test]
    fn only_a_renewed_access_token_of_the_same_sign_in_is_a_renewal() {
        let current = bundle(&credential("refresh-1", "key-1", "access-1"));
        let mut renewed = credential("refresh-1", "key-1", "access-2");
        renewed["google-ai-ultra"]["expires"] = 1_900_000_000_000_i64.into();
        renewed["google-ai-ultra"]["dpopNonce"] = "nonce".into();
        let incoming = bundle(&renewed);
        assert!(is_access_renewal(&current, &incoming));
        assert!(is_access_renewal(&incoming, &current));

        for changed in [
            credential("refresh-2", "key-1", "access-2"),
            credential("refresh-1", "key-2", "access-2"),
            credential("", "key-1", "access-2"),
            serde_json::json!({}),
            serde_json::json!([]),
        ] {
            assert!(!is_access_renewal(&current, &bundle(&changed)));
        }
        let mut extra = renewed.clone();
        extra["deepseek"] = serde_json::json!({"key": "other"});
        assert!(!is_access_renewal(&current, &bundle(&extra)));
        // A pair without a usable sign-in proves nothing, even when equal.
        let empty = bundle(&serde_json::json!({}));
        assert!(!is_access_renewal(&empty, &empty));

        let mut method = incoming.clone();
        method.method_id = "google-ai-ultra-subscription".into();
        assert!(!is_access_renewal(&current, &method));
        let mut schema = incoming;
        schema.portable_schema = "antigravity-auth-v1".into();
        assert!(!is_access_renewal(&current, &schema));
    }

    #[test]
    fn a_renewed_projection_offers_nothing_but_a_new_sign_in_is_seen() {
        let package = super::super::tests::package_from_source(include_str!(
            "../../../../plugins/matrix-pi-gemini/provider.json"
        ));
        let root = tempfile::tempdir().unwrap();
        let store = super::super::MachinePluginStore::new(
            root.path(),
            super::super::Platform::Linux,
            "x86_64".to_owned(),
        )
        .unwrap();
        let baseline = bundle(&credential("refresh-1", "key-1", "access-1"));
        store.materialize_bundle(&package, 1, &baseline).unwrap();
        let path = root.path().join(
            "provider-auth/providers/matrix-pi-gemini/runtime/generations/1/home/.pi/agent/auth.json",
        );
        let offered = |document: &Value| {
            std::fs::write(&path, document.to_string()).unwrap();
            store
                .projected_refresh_bundles(&package, &baseline)
                .unwrap()
        };
        assert_eq!(
            offered(&credential("refresh-1", "key-1", "access-2")),
            (Vec::new(), false)
        );
        let replaced = credential("refresh-2", "key-1", "access-2");
        assert_eq!(offered(&replaced), (vec![bundle(&replaced)], false));
    }
}
