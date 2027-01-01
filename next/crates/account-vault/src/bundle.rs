use anyhow::{Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};
use zeroize::{Zeroize, Zeroizing};

/// The portable credential as the Machine reads it. Values are base64.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub portable_schema: String,
    pub method_id: String,
    pub values: BTreeMap<String, String>,
}

impl Drop for Bundle {
    fn drop(&mut self) {
        self.values.values_mut().for_each(Zeroize::zeroize);
    }
}

impl fmt::Debug for Bundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Bundle(private)")
    }
}

/// Never carries the parser's text: it could quote the credential.
pub(crate) fn decode(plain: &[u8]) -> Result<Bundle> {
    serde_json::from_slice(plain).map_err(|_| anyhow!("damaged vault credential"))
}

/// What one provider's portable credential must look like, from its approved
/// package. `fingerprint` is the contract without its native-only methods.
#[derive(Clone, Debug)]
pub struct Contract {
    pub provider: String,
    pub fingerprint: String,
    pub portable_schema: String,
    pub projection_schema: String,
    /// The portable method, not the native one used to sign in.
    pub method: String,
    pub values: BTreeSet<String>,
}

impl Contract {
    pub(crate) fn check(&self, bundle: &Bundle) -> Result<()> {
        admit(
            &self.provider,
            &self.fingerprint,
            &self.portable_schema,
            &self.projection_schema,
        )?;
        ensure!(
            bundle.portable_schema == self.portable_schema
                && bundle.method_id == self.method
                && !self.values.is_empty()
                && bundle.values.keys().eq(self.values.iter()),
            "credential does not match its contract"
        );
        ensure!(
            bundle.values.values().all(
                |value| !value.is_empty() && STANDARD.decode(value).map(Zeroizing::new).is_ok()
            ),
            "credential value is not base64"
        );
        Ok(())
    }
}

/// Claude signs in natively and only in the old Matrix. No name or schema of
/// it may enter, whatever a package claims.
fn claude(provider: &str, schemas: [&str; 2]) -> bool {
    provider == "claude-code"
        || provider.starts_with("claude-code.")
        || schemas.iter().any(|schema| {
            schema
                .split(['-', '_', '.'])
                .any(|part| part == "anthropic")
                || schema.starts_with("claude-code-auth")
                || schema.starts_with("claude-config")
        })
}

pub(crate) fn admit(
    provider: &str,
    fingerprint: &str,
    portable: &str,
    projection: &str,
) -> Result<()> {
    ensure!(
        !claude(provider, [portable, projection]),
        "native_owned_credentials_required"
    );
    ensure!(
        !provider.is_empty()
            && provider.len() <= 64
            && provider
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "invalid provider id"
    );
    ensure!(
        fingerprint
            .strip_prefix("sha256:")
            .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())),
        "invalid contract fingerprint"
    );
    ensure!(
        [portable, projection]
            .iter()
            .all(|schema| !schema.is_empty()
                && schema.len() <= 128
                && schema.bytes().all(|b| b.is_ascii_graphic())),
        "invalid credential schema"
    );
    Ok(())
}

impl Bundle {
    /// Two program versions write different metadata beside the same tokens.
    /// Only a changed value that both sides carry is a refresh; otherwise two
    /// Machines would rewrite each other's file without end.
    pub(crate) fn materially_equals(&self, other: &Self) -> bool {
        self == other
            || (self.portable_schema == other.portable_schema
                && self.method_id == other.method_id
                && self.values.keys().eq(other.values.keys())
                && self
                    .values
                    .iter()
                    .all(|(key, value)| same(value, &other.values[key])))
    }
}

fn same(left: &str, right: &str) -> bool {
    let json = |value: &str| {
        let plain = Zeroizing::new(STANDARD.decode(value).ok()?);
        serde_json::from_slice::<serde_json::Value>(&plain).ok()
    };
    left == right
        || matches!((json(left), json(right)), (Some(left), Some(right)) if shared(&left, &right))
}

fn shared(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    let (Some(left), Some(right)) = (left.as_object(), right.as_object()) else {
        return left == right;
    };
    // `{}` becoming `{"token": ..}` is a sign-in, so one equal field is needed.
    let mut common = false;
    left.iter().all(|(key, value)| {
        right.get(key).is_none_or(|other| {
            common = true;
            shared(value, other)
        })
    }) && (common || (left.is_empty() && right.is_empty()))
}
