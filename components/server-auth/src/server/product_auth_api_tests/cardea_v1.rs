//! Exercise the real browser routes and cookie issuance against a loopback issuer.
use super::*;
use crate::oidc::{
    OidcProvider,
    cardea_v4::{V1_ISSUER, loopback_provider},
    pkce_challenge,
};
use axum::{Json, Router, body::Bytes, http::Uri};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use cardea_core::kernel_v4::{hybrid::PublicKey, machine};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const CALLBACK: &str = "https://matrix.stormbird.xyz/api/auth/providers/cardea/callback";
fn key(tag: u8) -> PublicKey {
    machine::SigningKey::from_seed(&[tag; 32]).public_key()
}
fn principal() -> String {
    B64.encode([7; 16])
}
#[derive(Default)]
struct Issuer {
    par: BTreeMap<String, String>,
    jtis: BTreeSet<String>,
    vectors: Value,
    variant: usize,
}
// Generate a fresh RSA issuer in memory and sign every negative case too.
fn vectors(nonce: &str) -> Value {
    let script = r#"
const {generateKeyPairSync,sign,createHash}=require('node:crypto');
const {publicKey,privateKey}=generateKeyPairSync('rsa',{modulusLength:3072});
const {e,kty,n}=publicKey.export({format:'jwk'});
const kid=createHash('sha256').update(JSON.stringify({e,kty,n})).digest('base64url');
const jwks={keys:[{e,kty,n,kid,use:'sig',alg:'RS256',extra:true}]};
const [iss,aud,nonce]=process.argv.slice(-3);
const iat=Math.floor(Date.now()/1000);
const enc=x=>Buffer.from(JSON.stringify(x)).toString('base64url');
const tokens=[{},{aud:'wrong'},{iss:'wrong'},{nonce:'wrong'},{sub:'wrong'},{exp:iat},{auth_time:iat-45},{alg:'HS256'}].map(({alg='RS256',...patch})=>{
const input=enc({kid,alg,typ:'JWT'})+'.'+enc({iss,aud,nonce,iat,exp:iat+300,auth_time:iat,sub:'owner',extra:true,...patch});
return input+'.'+sign('sha256',Buffer.from(input),privateKey).toString('base64url');
});
process.stdout.write(JSON.stringify({jwks,tokens}));
"#;
    let result = std::process::Command::new("bun")
        .args(["-e", script, V1_ISSUER, &principal(), nonce])
        .output()
        .unwrap();
    assert!(result.status.success());
    serde_json::from_slice(&result.stdout).unwrap()
}

impl Issuer {
    fn respond(&mut self, path: &str, body: Bytes) -> Value {
        match path {
            "/oidc/v1/jwks" => self.vectors["jwks"].clone(),
            "/oidc/v1/par" | "/oidc/v1/token" => {
                let fields: BTreeMap<_, _> =
                    url::form_urlencoded::parse(&body).into_owned().collect();
                let payload = machine::verify_jws(
                    &fields["client_assertion"],
                    "client-authentication+jwt",
                    &[key(1)],
                )
                .unwrap();
                let claims: Value = serde_json::from_slice(&payload).unwrap();
                assert_eq!(claims["iss"], principal());
                assert_eq!(claims["sub"], principal());
                assert_eq!(claims["aud"], V1_ISSUER);
                assert!(self.jtis.insert(claims["jti"].as_str().unwrap().into()));
                assert_eq!(
                    fields["client_assertion_type"],
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"
                );
                assert_eq!(fields["client_id"], principal());
                assert_eq!(fields["redirect_uri"], CALLBACK);
                if path.ends_with("/par") {
                    assert_eq!(fields["scope"], "openid");
                    assert_eq!(fields["code_challenge_method"], "S256");
                    self.vectors = vectors(&fields["nonce"]);
                    self.par = fields;
                    return json!({"request_uri":format!("urn:ietf:params:oauth:request_uri:{}",B64.encode([self.variant as u8;32])),"expires_in":300,"extra":1});
                }
                assert_eq!(fields["code"], B64.encode([9; 32]));
                assert_eq!(
                    pkce_challenge(&fields["code_verifier"]).unwrap(),
                    self.par["code_challenge"]
                );
                json!({"id_token":self.vectors["tokens"][self.variant],"access_token":"opaque","scope":"openid","token_type":"Bearer","expires_in":300,"extra":1})
            }

            _ => panic!("unexpected issuer endpoint {path}"),
        }
    }
}

#[tokio::test]
async fn cardea_v1_browser_loopback() -> anyhow::Result<()> {
    install_rustls();
    let stub = Arc::new(parking_lot::Mutex::new(Issuer::default()));
    let worker = stub.clone();
    let app = Router::new().fallback(move |uri: Uri, body: Bytes| {
        let reply = worker.lock().respond(uri.path(), body);
        async move { Json(reply) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (store, root) = test_store().await;
    store.insert_user(&make_owner_user("owner")).await?;
    let seed = root.join("seed");
    let path = root.join("profile");
    std::fs::write(&seed, B64.encode([1; 32]))?;
    std::fs::write(&path,json!({"protocol":"v1","issuer":V1_ISSUER,"origin":"https://cardea.stormbird.xyz","client_id":principal(),
       "kid":key(1).key_id(),"client_private_key_file":seed,"account_epoch":1,"key_generation":2,
       "capability_generation":3,"redirect_uri":CALLBACK,"subject":"owner","account":"owner",
       "action_audience":"https://matrix.stormbird.xyz","receipt_jwk":machine::PublicJwk::new(&key(4)).unwrap()}).to_string())?;
    for f in [&seed, &path] {
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o600))?;
    }
    let provider = loopback_provider(Arc::new(OidcProvider::load(&path)?), port);
    let mut state = auth_state(Hub::new(), Some(store));
    state.public_origins = Arc::new(vec!["https://matrix.stormbird.xyz".into()]);
    state.product_authentication = Arc::new(
        crate::auth_plugins::ProductAuthentication::test_default(Some(provider)),
    );
    let (base, handle) = spawn_auth(state).await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let get = |route: &str| {
        client
            .get(format!("{base}/api/auth/providers/cardea/{route}"))
            .header("x-forwarded-proto", "https")
            .header("x-forwarded-host", "matrix.stormbird.xyz")
    };
    for variant in 0..8 {
        stub.lock().variant = variant;
        let start = get("start").send().await?;
        assert_eq!(start.status(), StatusCode::SEE_OTHER);
        assert!(
            start.headers()[header::LOCATION]
                .to_str()?
                .starts_with(&format!("{V1_ISSUER}/authorize?"))
        );
        let cookie = cookie_header(&set_cookie(&start, crate::oidc::TRANSACTION_COOKIE).unwrap());
        let state = stub.lock().par["state"].clone();
        let callback = || {
            get("callback").header(header::COOKIE, &cookie).query(&[
                ("state", state.clone()),
                ("code", B64.encode([9; 32])),
                ("iss", V1_ISSUER.to_owned()),
            ])
        };
        let reply = callback().send().await?;
        assert_eq!(
            set_cookie(&reply, USER_SESSION_COOKIE).is_some(),
            variant == 0,
            "variant {variant} HTTP {}",
            reply.status()
        );
        if variant == 0 {
            assert_eq!(reply.status(), StatusCode::SEE_OTHER);
            assert!(set_cookie(&callback().send().await?, USER_SESSION_COOKIE).is_none());
        }
    }
    assert_eq!(stub.lock().jtis.len(), 16);
    handle.abort();
    server.abort();
    let _ = handle.await;
    let _ = server.await;
    Ok(())
}
