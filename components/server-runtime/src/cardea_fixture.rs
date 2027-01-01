//! A protected v1 profile using the deployment loopback issuer's test keys.
use crate::oidc::{
    OidcProvider,
    cardea_v4::{V1_ISSUER, loopback_provider},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use cardea_core::kernel_v4::machine;
use serde_json::json;
use std::{fs, path::Path, sync::Arc};

pub(crate) fn v1_provider(root: &Path, port: u16) -> Arc<OidcProvider> {
    use std::os::unix::fs::PermissionsExt;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let ed_key = |tag| machine::SigningKey::from_seed(&[tag; 32]);
    let seed = root.join("seed");
    let config = root.join("config");
    fs::write(&seed, B64.encode([1; 32])).unwrap();
    fs::write(
        &config,
        json!({
            "protocol":"v1","issuer":V1_ISSUER,"origin":"https://cardea.stormbird.xyz",
            "client_id":B64.encode([1;16]),"kid":ed_key(1).public_key().key_id(),
            "client_private_key_file":seed,"account_epoch":1,"key_generation":1,
            "capability_generation":2,"subject":"owner","account":"operator",
            "redirect_uri":"https://matrix.stormbird.xyz/api/auth/providers/cardea/callback",
            "action_audience":"https://matrix.stormbird.xyz",
            "receipt_jwk":machine::PublicJwk::new(&ed_key(4).public_key()).unwrap()
        })
        .to_string(),
    )
    .unwrap();
    for file in [&seed, &config] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    loopback_provider(Arc::new(OidcProvider::load(&config).unwrap()), port)
}
