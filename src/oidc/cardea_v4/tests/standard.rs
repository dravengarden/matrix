//! Loopback Cardea issuer. Only the transport destination changes in tests.
use super::*;
use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, Uri},
};
use std::sync::Arc;

fn key(tag: u8) -> machine::SigningKey {
    machine::SigningKey::from_seed(&[tag; 32])
}
fn jwk(tag: u8) -> machine::PublicJwk {
    machine::PublicJwk::new(&key(tag).public_key()).unwrap()
}

fn standard(dir: &Path) -> Value {
    let path = dir.join("ed25519");
    write_seed(&path, B64.encode([1; 32]).as_bytes());
    json!({"protocol":"v1","issuer":V1_ISSUER,"origin":ORIGIN,"client_id":principal(),
        "kid":jwk(1).kid,"client_private_key_file":path,"account_epoch":1,"key_generation":2,
        "capability_generation":3,"redirect_uri":CALLBACK,"subject":"owner","account":"draven",
        "action_audience":MATRIX_AUD,"receipt_jwk":jwk(4)})
}

#[test]
fn cardea_v1_selects_only_one_profile() {
    let dir = tempfile::tempdir().unwrap();
    let v4 = config(dir.path());
    let v1 = standard(dir.path());
    let path = dir.path().join("profile");
    for (profile, version) in [(&v4, "v4"), (&v1, "v1")] {
        write_json(&path, profile);
        assert_eq!(
            OidcProvider::load(&path).unwrap().v4().unwrap().protocol(),
            version
        );
    }
    for (name, value) in [
        ("protocol", json!("v2")),
        ("issuer", json!(ISSUER)),
        ("kid", json!(jwk(2).kid)),
        (
            "client_private_key_file",
            v4["client_private_key_file"].clone(),
        ),
        (
            "redirect_uri",
            json!("https://example.org/api/auth/providers/cardea/callback"),
        ),
        ("receipt_jwk", json!(jwk(1))),
        ("extra", json!(true)),
        ("environment", json!("development")),
    ] {
        let mut invalid = v1.clone();
        invalid[name] = value;
        write_json(&path, &invalid);
        assert!(OidcProvider::load(&path).is_err(), "{name}");
    }
    write_json(&path, &v1);
    for bad in [
        format!("{}=", B64.encode([1; 32])),
        B64.encode([2; 32]),
        B64.encode([1; 31]),
    ] {
        write_seed(&dir.path().join("ed25519"), bad.as_bytes());
        assert!(OidcProvider::load(&path).is_err());
    }
    write_json(&path, &v4);
    assert!(OidcProvider::load(&path).is_ok());
}

#[derive(Default)]
struct Issuer {
    jtis: BTreeSet<String>,
    receipt: Value,
    digest: String,
    consumed: bool,
}

impl Issuer {
    fn proof(&mut self, token: &str, typ: &str, aud: &str) -> Value {
        let payload = machine::verify_jws(token, typ, &[key(1).public_key()]).unwrap();
        let claims: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(claims["iss"], principal());
        assert_eq!(claims["sub"], principal());
        assert_eq!(claims["aud"], aud);
        assert!(self.jtis.insert(claims["jti"].as_str().unwrap().into()));
        claims
    }
    fn respond(&mut self, path: &str, headers: HeaderMap, body: Bytes) -> Value {
        match path {
            "/v1/jwks/access" => return json!({"keys":[jwk(3)]}),
            "/v1/jwks/receipt" => return json!({"keys":[jwk(4)]}),
            "/v1/jwks/lease" => return json!({"keys":[jwk(5)]}),
            _ => {}
        }
        let proof = self.proof(
            headers["cardea-assertion"].to_str().unwrap(),
            "cardea-assertion+jwt",
            &format!("{ORIGIN}{path}"),
        );
        assert_eq!(proof["body_digest"], digest_v4(&body));
        let input: Value = serde_json::from_slice(&body).unwrap();
        if path == "/v1/actions" {
            assert_eq!(input["action_digest"], self.digest);
            return json!({"request_id":request_id(),"phase":"pending","revision":0,"extra":1});
        }
        if path == format!("/v1/actions/{}/status", request_id()) {
            assert_eq!(input, json!({}));
            return self.receipt.clone();
        }
        assert_eq!(path, format!("/v1/actions/{}/consume", request_id()));
        assert!(!self.consumed);
        self.consumed = true;
        assert_eq!(input["receipt_jti"], jti());
        assert_eq!(input["intent_id"], intent());
        assert_eq!(input["expected_revision"], 2);
        json!({"phase":"consumed","revision":4,"consumed":true,"intent_id":intent(),"receipt_jti":jti(),
      "approved_digest":input["approved_digest"],"consumed_at":self.receipt["deadline"].as_u64().unwrap()-120,"deadline":self.receipt["deadline"],"extra":true})
    }
}

#[tokio::test]
async fn cardea_v1_deployment_loopback() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let stub = Arc::new(parking_lot::Mutex::new(Issuer::default()));
    let worker = stub.clone();
    let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
        let reply = worker.lock().respond(uri.path(), headers, body);
        async move { Json(reply) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let dir = tempfile::tempdir()?;
    let mut provider = load(&serde_json::to_vec(&standard(dir.path()))?)?;
    let RuntimeClientAuthentication::CardeaV4(profile) = &mut provider.client_authentication else {
        unreachable!()
    };
    Arc::get_mut(profile).unwrap().config.origin = format!("http://{}", listener.local_addr()?);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let profile = provider.v4().unwrap();
    let db = store().await?;
    let mut deploy = serde_json::to_value(sample_install_action(profile).action_v2())?;
    deploy["operation"] = json!(OP_DEPLOY_ACTIVATE);
    deploy["parameters"] = json!({"target_host_id":"host","component_id":"component","artifact_digest":digest_fixture(1),"expected_current_digest":"initial","manifest_digest":digest_fixture(2),"policy_revision":"policy","release_id":"release"});
    let action = profile.deploy_activate_action(&serde_json::to_vec(&deploy)?)?;
    let time = now_seconds()?;
    let (decision, grant, body) = receipt_facts(&action, time);
    let receipt = machine::Receipt::issue(&decision, &grant, body).map_err(invalid)?;
    let token = key(4).sign_jws(
        SigningSet::Receipt.typ(),
        &receipt.canonical().map_err(invalid)?,
    );
    stub.lock().digest = receipt.action_digest;
    stub.lock().receipt = approved_status(&token, 2, time);
    assert_eq!(profile.submit(&db, &intent(), &action).await?, request_id());
    assert_eq!(
        profile
            .consume(&db, &intent(), &action, &polled_approval())
            .await?
            .deadline,
        receipt.exp
    );
    assert!(stub.lock().consumed);
    assert!(
        db.start_v4_install(&intent(), action.binding(), time as i64)
            .await?
    );
    assert!(
        profile
            .consume(&db, &intent(), &action, &polled_approval())
            .await
            .is_err()
    );
    server.abort();
    let _ = server.await;
    Ok(())
}

#[tokio::test]
async fn cardea_v1_concurrent_status_waits_after_slow_down_and_stays_pending() -> Result<()> {
    use axum::http::StatusCode;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let dir = tempfile::tempdir()?;
    let provider = loopback_provider(
        Arc::new(load(&serde_json::to_vec(&standard(dir.path()))?)?),
        listener.local_addr()?.port(),
    );
    let profile = provider.v4().unwrap();
    let db = store().await?;
    let action = sample_install_action(profile);
    let id = intent();
    let approval = polled_approval();
    db.reserve_v4_intent(&id, action.binding()).await?;
    db.bind_v4_request(&id, action.binding(), &approval.request_id)
        .await?;

    let calls = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let observed = calls.clone();
    let app = Router::new().fallback(move |uri: Uri| {
        let times = observed.clone();
        async move {
            assert_eq!(uri.path(), format!("/v1/actions/{}/status", request_id()));
            let first = {
                let mut events = times.lock();
                events.push(Instant::now());
                events.len() == 1
            };
            if first {
                tokio::time::sleep(Duration::from_millis(450)).await;
                times.lock().push(Instant::now());
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    [(CONTENT_TYPE, "application/problem+json")],
                    Json(json!({"code":"slow_down","request_id":"trace"})),
                );
            }
            (
                StatusCode::OK,
                [(CONTENT_TYPE, "application/json")],
                Json(json!({"phase":"pending","revision":0})),
            )
        }
    });
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let poll = || profile.admit(&db, &id, &action, &approval);
    let (first, second) = tokio::join!(poll(), poll());
    server.abort();
    let _ = server.await;
    assert!(first?.is_none() && second?.is_none());
    assert!(db.v4_intent(&id).await?.receipt_jti.is_none());
    let events = calls.lock();
    assert_eq!(events.len(), 3);
    assert!(events[2].duration_since(events[1]) >= Duration::from_secs(3));
    Ok(())
}
