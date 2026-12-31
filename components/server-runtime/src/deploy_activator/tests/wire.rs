use super::*;
use crate::{
    oidc::{
        OidcProvider,
        cardea_v4::{Profile, V1_ISSUER, cardea_v4_loopback_provider, loopback_provider},
    },
    store::Store,
};
use axum::{
    Json, Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
    routing::post,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use cardea_core::{
    kernel_v4::hybrid::{
        PublicKey, SEED_LEN, SigningKey as HybridSigningKey, SigningSet, sign_jws, verify_jws,
    },
    kernel_v4::machine,
    review_v4::{
        ConsumerClaims, ConsumerV2, DecisionV2, PresentationMode, PurposeV2, ReceiptBody,
        ReceiptClaims, ReceiptGrant, VerdictV4, digest_v4,
    },
};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use tokio::net::TcpListener;

fn key(tag: u8) -> HybridSigningKey {
    HybridSigningKey::from_seed(&std::array::from_fn::<_, SEED_LEN, _>(|i| {
        tag.wrapping_mul(37).wrapping_add(i as u8)
    }))
}

fn ed_key(tag: u8) -> machine::SigningKey {
    machine::SigningKey::from_seed(&[tag; 32])
}

fn v1_provider(root: &Path, port: u16) -> Arc<OidcProvider> {
    use std::os::unix::fs::PermissionsExt;
    let _ = rustls::crypto::ring::default_provider().install_default();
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

fn issue<const V1: bool>(profile: &Profile) -> (CardeaApprovalProof, Value) {
    let pins = profile.receipt_profile("policy-1");
    let intent_id = B64.encode([9; 16]);
    let canonical = pins
        .action(&request(b"secret", None, None), &intent_id)
        .unwrap();
    let action = profile
        .deploy_activate_action(canonical.as_bytes())
        .unwrap();
    if !V1 {
        assert_eq!(action.binding(), digest_v4(canonical.as_bytes()));
    }
    let approved = action.action_v2().as_approved();
    let now = chrono::Utc::now().timestamp();
    let decision = DecisionV2 {
        purpose: PurposeV2::ActionAuthorize,
        account_epoch: 1,
        request_id: [3; 32],
        requester_id: [1; 16],
        requester_key_generation: 1,
        requester_capability_generation: 2,
        consumer: Some(ConsumerV2 {
            id: [1; 16],
            key_generation: 1,
            capability_generation: 2,
            catalog_digest: [11; 32],
            operation_digest: [22; 32],
        }),
        environment: pins.environment,
        pending_deadline: now as u64 + 300,
        action_digest: Sha256::digest(canonical).into(),
        ui_digest: Sha256::digest(b"null").into(),
        approved_digest: approved.digest().unwrap(),
        presentation_mode: PresentationMode::None,
        decision: VerdictV4::Approve,
    };
    let grant = ReceiptGrant {
        subject: "owner",
        audience: "https://matrix.stormbird.xyz",
        uv_at: now - 1,
        approval_time: now,
        lifetime_secs: 120,
        jti: [4; 16],
    };
    let body = ReceiptBody::ActionAuthorize {
        consumer: ConsumerClaims {
            id: B64.encode([1; 16]),
            key_generation: 1,
            capability_generation: 2,
            catalog_digest: B64.encode([11; 32]),
            operation_digest: B64.encode([22; 32]),
        },
        operation: "deploy.activate".into(),
        resource: None,
        approved,
    };
    let receipt = ReceiptClaims::<V1>::issue(&decision, &grant, body).unwrap();
    let token = if V1 {
        ed_key(4).sign_jws(SigningSet::Receipt.typ(), &receipt.canonical().unwrap())
    } else {
        sign_jws(
            &key(4),
            SigningSet::Receipt.typ(),
            &receipt.canonical().unwrap(),
            &[5; 32],
        )
    };
    let reply = json!({
        "phase":"consumed", "consumed":true, "revision":7,
        "intent_id":intent_id, "receipt_jti":receipt.jti,
        "approved_digest":receipt.approved_digest, "consumed_at":now, "deadline":receipt.exp,
    });
    (
        CardeaApprovalProof {
            intent_id,
            request_id: receipt.request_id,
            revision: 5,
            receipt: token,
        },
        reply,
    )
}

#[derive(Clone, Copy)]
enum Reply {
    Ok,
    Lost,
    Pending,
    Wrong(&'static str),
    Expired,
    Refused(StatusCode, &'static str),
}

struct Worker {
    v1: bool,
    jwks_attempts: usize,
    replies: VecDeque<Reply>,
    committed: Option<Value>,
    proofs: HashSet<String>,
    calls: Vec<String>,
}

impl Worker {
    fn jwks(&mut self, path: &str) -> (StatusCode, Json<Value>) {
        let tag = match path {
            "/v1/jwks/access" => 3,
            "/v1/jwks/receipt" => {
                self.jwks_attempts += 1;
                if self.jwks_attempts == 1 {
                    return (StatusCode::SERVICE_UNAVAILABLE, Json(Value::Null));
                }
                4
            }
            "/v1/jwks/lease" => 5,
            _ => panic!("unexpected JWKS path"),
        };
        let jwk = machine::PublicJwk::new(&ed_key(tag).public_key()).unwrap();
        (StatusCode::OK, Json(json!({"keys":[jwk]})))
    }

    fn respond(
        &mut self,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
        reply: &Value,
    ) -> (StatusCode, Json<Value>) {
        let path = uri.to_string();
        let step = if self.committed.is_some() {
            "reconcile"
        } else {
            "consume"
        };
        let version = if self.v1 { "v1" } else { "v4" };
        assert_eq!(
            path,
            format!("/{version}/actions/{}/{step}", B64.encode([3; 32]))
        );
        assert_eq!(headers["content-type"], "application/json");
        let mut expected =
            json!({"intent_id":reply["intent_id"], "receipt_jti":reply["receipt_jti"]});
        if step == "consume" {
            expected["expected_revision"] = json!(5);
            expected["approved_digest"] = reply["approved_digest"].clone();
        }
        expected.sort_all_objects();
        assert_eq!(&body[..], expected.to_string().as_bytes());
        let assertion = headers["cardea-assertion"].to_str().unwrap();
        let typ = "cardea-assertion+jwt";
        let payload = if self.v1 {
            machine::verify_jws(assertion, typ, &[ed_key(1).public_key()])
        } else {
            let key = key(1);
            let public = PublicKey::from_bytes(key.alg(), key.public_key()).unwrap();
            verify_jws(assertion, typ, &[public])
        }
        .unwrap();
        let claims: Value = serde_json::from_slice(&payload).unwrap();
        let jti = claims["jti"].as_str().unwrap();
        assert_eq!(B64.decode(jti).unwrap().len(), 16);
        assert!(self.proofs.insert(jti.into()));
        let t = claims["iat"].as_i64().unwrap();
        assert!(t.abs_diff(chrono::Utc::now().timestamp()) < 10);
        let url = format!("https://cardea.stormbird.xyz{path}");
        let principal = B64.encode([1; 16]);
        assert_eq!(
            claims,
            json!({
                "iss":principal,"sub":principal,"htm":"POST","htu":url,"aud":url,
                "jti":jti,"iat":t,"exp":t+60,"body_digest":digest_v4(&body),
                "key_generation":1,"capability_generation":2,"account_epoch":1,
            })
        );
        self.calls.push(step.into());
        let response = self.replies.pop_front().unwrap();
        if let Reply::Refused(status, error) = response {
            return (status, Json(json!({"error":error})));
        }
        let mut result = self.committed.get_or_insert_with(|| reply.clone()).clone();
        match response {
            Reply::Ok => {}
            Reply::Lost => return (StatusCode::INTERNAL_SERVER_ERROR, Json(Value::Null)),
            Reply::Pending => result = json!({"consumed":false}),
            Reply::Wrong(field) => {
                result[field] = match field {
                    "revision" => json!(8),
                    "approved_digest" => json!(B64.encode([99; 32])),
                    "deadline" => json!(reply["deadline"].as_i64().unwrap() + 1),
                    _ => json!(B64.encode([99; 16])),
                }
            }
            Reply::Expired => result["deadline"] = json!(chrono::Utc::now().timestamp()),
            Reply::Refused(..) => unreachable!(),
        }
        (StatusCode::OK, Json(result))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
    provider: Arc<OidcProvider>,
    db: Store,
    worker: Arc<Mutex<Worker>>,
    server: tokio::task::JoinHandle<()>,
    proof: CardeaApprovalProof,
    floors: Arc<Mutex<Vec<String>>>,
    pool: Arc<DeployPool<Backend>>,
}

impl Fixture {
    async fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self::with_interface::<false>(replies).await
    }

    async fn with_interface<const V1: bool>(replies: impl IntoIterator<Item = Reply>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let provider = if V1 {
            v1_provider(dir.path(), port)
        } else {
            cardea_v4_loopback_provider(dir.path(), port)
        };
        let db = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        db.migrate().await.unwrap();
        let (proof, reply) = issue::<V1>(provider.v4().unwrap());
        let worker = Arc::new(Mutex::new(Worker {
            v1: V1,
            jwks_attempts: 0,
            replies: replies.into_iter().collect(),
            committed: None,
            proofs: HashSet::new(),
            calls: vec![],
        }));
        let shared = worker.clone();
        let keys = worker.clone();
        let app = Router::new().route(
            "/{*path}",
            post(
                move |uri: Uri, headers: HeaderMap, body: Bytes| async move {
                    shared.lock().unwrap().respond(uri, headers, body, &reply)
                },
            )
            .get(move |uri: Uri| async move {
                assert!(V1);
                keys.lock().unwrap().jwks(uri.path())
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            path: dir.path().join("state"),
            _dir: dir,
            provider,
            db,
            worker,
            server,
            proof,
            floors: Default::default(),
            pool: DeployPool::new(Backend, 256),
        }
    }

    fn open(&self, host: impl DeployHost + 'static) -> DeployActivator {
        DeployActivator::open(
            &self.path,
            self.provider.v4().unwrap().receipt_profile("policy-1"),
            host,
            CardeaV4DeployConsumeClient::new(self.provider.clone(), self.db.clone()).unwrap(),
        )
        .unwrap()
    }

    // Reopen the file on every attempt to exercise recovery across process loss.
    async fn activate(&self) -> Result<Outcome, Error> {
        let a = self.open(FloorHost {
            path: self.path.clone(),
            floors: self.floors.clone(),
            fail_commit: false,
            fail_floor: false,
        });
        let mut req = request(b"secret", None, None);
        req.approval_proof = Some(CardeaApprovalProof {
            intent_id: self.proof.intent_id.clone(),
            request_id: self.proof.request_id.clone(),
            revision: self.proof.revision,
            receipt: self.proof.receipt.clone(),
        });
        a.activate_pack(req, b"secret".to_vec(), self.pool.clone())
            .await
            .map_err(|e| e.downcast().unwrap())
    }

    fn assert_prepared(&self) {
        assert_eq!(snapshot(&self.path)["consumed"][0]["phase"], "Prepared");
        assert!(self.pool.diagnostics().active_generation_id.is_none());
        assert!(self.floors.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn signed_consume_swaps_accepts_and_advances_floor() {
    let f = Fixture::new([Reply::Ok]).await;
    assert_eq!(f.activate().await, Ok(Outcome::CardeaApproved));
    assert_eq!(f.worker.lock().unwrap().calls, ["consume"]);
    assert_eq!(
        f.pool.diagnostics().active_generation_id,
        Some(digest(b"secret"))
    );
    assert_eq!(*f.floors.lock().unwrap(), [digest(b"secret")]);
    let store = FileDeployApprovalStore::open(&f.path).unwrap();
    assert_eq!(store.accepted()[0].artifact_digest, digest(b"secret"));
    f.pool.shutdown().await.unwrap();
}

#[tokio::test]
async fn lost_consume_recovers_once_then_rejects_replay_locally() {
    let f = Fixture::new([Reply::Lost, Reply::Ok]).await;
    assert_eq!(f.activate().await, Err(Error::PersistenceFailed));
    f.assert_prepared();
    assert_eq!(f.activate().await, Ok(Outcome::CardeaApproved));
    assert_eq!(
        f.pool.diagnostics().active_generation_id,
        Some(digest(b"secret"))
    );
    assert_eq!(snapshot(&f.path)["consumed"][0]["phase"], "Started");
    assert_eq!(f.activate().await, Err(Error::ReceiptReplayed));
    assert_eq!(f.worker.lock().unwrap().calls, ["consume", "reconcile"]);
    f.pool.shutdown().await.unwrap();
}

#[tokio::test]
async fn inconclusive_reconciliation_never_starts_or_reconsumes() {
    use Error::{PersistenceFailed, ReceiptExpired, ReceiptReplayed};
    use Reply::*;
    let cases = [
        (Lost, PersistenceFailed),
        (Pending, PersistenceFailed),
        (Wrong("approved_digest"), PersistenceFailed),
        (Wrong("receipt_jti"), PersistenceFailed),
        (Wrong("revision"), PersistenceFailed),
        (Wrong("intent_id"), PersistenceFailed),
        (Wrong("deadline"), PersistenceFailed),
        (Expired, ReceiptExpired),
        (Refused(StatusCode::GONE, "gone"), ReceiptExpired),
        (Refused(StatusCode::CONFLICT, "busy"), PersistenceFailed),
        (Refused(StatusCode::CONFLICT, "unknown"), PersistenceFailed),
        (Refused(StatusCode::CONFLICT, "consumed"), ReceiptReplayed),
        (Refused(StatusCode::CONFLICT, "conflict"), ReceiptReplayed),
        (
            Refused(StatusCode::CONFLICT, "idempotency_conflict"),
            ReceiptReplayed,
        ),
    ];
    let f = Fixture::new(cases.map(|(reply, _)| reply)).await;
    for (_, expected) in cases {
        assert_eq!(f.activate().await.unwrap_err(), expected);
        f.assert_prepared();
    }
    let worker = f.worker.lock().unwrap();
    assert!(worker.replies.is_empty());
    assert_eq!(worker.calls[0], "consume");
    assert!(worker.calls[1..].iter().all(|s| s == "reconcile"));
}

#[tokio::test]
async fn normal_and_recovery_work_with_listener_stopped() {
    let mut f = Fixture::new([Reply::Ok]).await;
    assert_eq!(f.activate().await, Ok(Outcome::CardeaApproved));
    f.pool.shutdown().await.unwrap();
    assert_eq!(
        std::mem::take(&mut f.worker.lock().unwrap().calls),
        ["consume"]
    );
    f.server.abort();
    assert!((&mut f.server).await.unwrap_err().is_cancelled());
    let a = f.open(Host { writer: None });
    for (bytes, expected) in [
        (b"secret".as_slice(), Outcome::RollbackToLastAccepted),
        (b"read".as_slice(), Outcome::Normal),
    ] {
        let pool = DeployPool::new(Backend, 256);
        assert_eq!(
            a.activate_pack(
                request(bytes, Some(b"secret"), None),
                bytes.to_vec(),
                pool.clone()
            )
            .await
            .unwrap(),
            expected
        );
        pool.shutdown().await.unwrap();
    }
    assert!(f.worker.lock().unwrap().calls.is_empty());
}

#[tokio::test]
async fn cardea_v1_jwks_failure_before_fence_allows_one_consume_after_reopen() {
    let f = Fixture::with_interface::<true>([Reply::Ok]).await;
    assert_eq!(f.activate().await, Err(Error::PersistenceFailed));
    assert!(snapshot(&f.path)["consumed"].as_array().unwrap().is_empty());
    assert!(f.worker.lock().unwrap().calls.is_empty());
    assert_eq!(f.activate().await, Ok(Outcome::CardeaApproved));
    assert_eq!(f.activate().await, Err(Error::ReceiptReplayed));
    assert_eq!(f.worker.lock().unwrap().jwks_attempts, 2);
    assert_eq!(f.worker.lock().unwrap().calls, ["consume"]);
    f.pool.shutdown().await.unwrap();
    f.server.abort();
    let _ = f.server.await;
}
