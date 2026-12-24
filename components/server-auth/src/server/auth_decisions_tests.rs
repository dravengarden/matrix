//! Which requests pass the product API for a credential that is good, unknown,
//! expired, revoked, of a disabled user, or when the Store cannot answer.
//! Recorded before the auth rows got a source of their own; a changed line is a
//! changed decision. All names are made up. Record on purpose with
//! `RECORD_AUTH=1`.
use super::product_continuation::test_fixtures::Harness;
use super::*;
use crate::admin::AdminRole;
use crate::store::{ProductApiToken, ProductUser, ProductUserSession};
use serde_json::{Value, json};

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/server/auth_decisions_tests.json"
);
const HOUR: i64 = 3_600_000;
const OTHER: &str = "dddddddddddddddddddddddddddddddd";
const DEVICE: &str = "11111111111111111111111111111111";

const REQUESTS: [(&str, &str, bool); 11] = [
    ("GET", "/healthz", false),
    ("GET", "/api/usage", false),
    ("GET", "/api/sessions/mine", false),
    ("GET", "/api/sessions/theirs", false),
    ("GET", "/api/sessions/none", false),
    ("POST", "/api/sessions/mine/rename", false),
    ("POST", "/api/sessions/theirs/rename", false),
    ("POST", "/api/sessions/mine/rename", true),
    ("GET", "/api/admission/profiles", false),
    ("POST", "/api/providers/catalog/refresh", false),
    ("GET", "/api/admin/overview", false),
];

fn cookie(value: &str) -> String {
    format!("{}={value}", crate::product_auth::USER_SESSION_COOKIE)
}

#[derive(Clone, Copy, Debug)]
enum Credential {
    None,
    Unknown,
    Cookie,
    LateCookie,
    AutomationCookie,
    OldPrimary,
    Token,
    LateToken,
    Device,
    DeviceOfAnother,
    ProofForAnotherPath,
    Automation,
}

#[derive(Clone, Copy, Debug)]
enum Change {
    Nothing,
    Revoked,
    RevokedByAnother,
    Disabled,
    PasskeyDue,
    NoAnswer,
}

struct World {
    h: Harness,
    key: ed25519_dalek::SigningKey,
    device_token: Option<String>,
    credential: Credential,
}

impl World {
    async fn new(credential: Credential, role: AdminRole) -> Self {
        let mut h = Harness::file_backed().await;
        h.authentication.automation.enabled = true;
        h.authentication.passkeys.enabled = true;
        h.authentication.passkeys.session_refresh_enabled = true;
        h.role(role);
        let now = auth_now_ms();
        let other = ProductUser {
            id: OTHER.into(),
            username: "other".into(),
            ..h.user.clone()
        };
        h.store.insert_user(&other).await.unwrap();
        for (id, owner) in [("mine", &h.user), ("theirs", &other)] {
            h.hub.create_session(crate::core::SessionRegistration {
                id: id.into(),
                provider: "codex".into(),
                provider_account_id: Default::default(),
                provider_version: "1".into(),
                provider_generation_digest: "digest".into(),
                provider_auth_generation: None,
                provider_behavior: None,
                machine_id: "machine".into(),
                workspace_id: None,
                workspace_name: None,
                workspace_source_path: None,
                execution_binding: None,
                cwd: "/made/up".into(),
                title: String::new(),
                origin: crate::core::SessionOrigin::Web,
                system: false,
                owner_user_id: Some(owner.id.clone()),
                owner_username: Some(owner.username.clone()),
            });
        }
        let key = crate::client_auth::new_signing_key().unwrap();
        let mut world = Self {
            h,
            key,
            device_token: None,
            credential,
        };
        world.issue(now).await;
        world
    }

    async fn issue(&mut self, now: i64) {
        use Credential as C;
        let h = &self.h;
        let public = crate::client_auth::public_key_to_base64(&self.key);
        match self.credential {
            C::None | C::Unknown => {}
            C::Cookie | C::LateCookie | C::AutomationCookie | C::OldPrimary => {
                let late = matches!(self.credential, C::LateCookie);
                let old = matches!(self.credential, C::OldPrimary);
                let row = ProductUserSession {
                    token_hash: crate::admin::hex_sha256(b"made-up-cookie"),
                    session_id: "made-up-sign-in-1".into(),
                    user_id: h.user.id.clone(),
                    client_kind: "browser".into(),
                    principal_class: match self.credential {
                        C::AutomationCookie => "automation".into(),
                        _ => "human".into(),
                    },
                    created_at_ms: now - 2 * HOUR,
                    expires_at_ms: if late { now - 1_000 } else { now + HOUR },
                    last_seen_at_ms: now,
                    user_agent: None,
                    passkey_verified_at_ms: None,
                    primary_authenticated_at_ms: if old { now - 400 * 24 * HOUR } else { now },
                    primary_auth_method: Some("password".into()),
                    revoked_at_ms: None,
                    revoke_reason: None,
                    auth_provider_id: None,
                    auth_issuer: None,
                    auth_subject: None,
                    auth_sid: None,
                    id_token_ciphertext: None,
                };
                h.store.insert_user_session(&row).await.unwrap();
            }
            C::Token | C::LateToken => {
                let late = matches!(self.credential, C::LateToken);
                let row = ProductApiToken {
                    id: "a".repeat(32),
                    user_id: h.user.id.clone(),
                    name: "made up".into(),
                    token_prefix: "cow_made".into(),
                    token_hash: crate::admin::hex_sha256(b"cow_made-up-token"),
                    created_at_ms: now - 2 * HOUR,
                    expires_at_ms: Some(if late { now - 1_000 } else { now + HOUR }),
                    last_used_at_ms: None,
                    revoked_at_ms: None,
                };
                h.store.insert_user_api_token(&row).await.unwrap();
            }
            C::Device | C::DeviceOfAnother | C::ProofForAnotherPath => {
                let owner = match self.credential {
                    C::DeviceOfAnother => OTHER,
                    _ => &h.user.id,
                };
                persist_fixture_device(&h.store, owner, DEVICE, &public).await;
                let issued = h.devices.issue(DEVICE, &h.user.id, &public, now).unwrap();
                self.device_token = Some(issued.0);
            }
            C::Automation => {
                let scopes = vec!["sessions:write".into()];
                let issued = h
                    .devices
                    .issue_automation(DEVICE, &h.user.id, &public, scopes, now, 60_000)
                    .unwrap();
                self.device_token = Some(issued.0);
            }
        }
    }

    async fn change(&self, change: Change) {
        let (store, user, now) = (&self.h.store, &self.h.user.id, auth_now_ms());
        match change {
            Change::Nothing => {}
            Change::Revoked | Change::RevokedByAnother => {
                let by = match change {
                    Change::Revoked => user.as_str(),
                    _ => OTHER,
                };
                let sessions = store
                    .revoke_user_session_for_user(by, "made-up-sign-in-1", "logout", now)
                    .await
                    .unwrap();
                let tokens = store
                    .revoke_user_api_token_for_user(by, &"a".repeat(32))
                    .await
                    .unwrap();
                let devices = store
                    .revoke_user_device_for_user(by, DEVICE, now)
                    .await
                    .unwrap();
                assert!(sessions + tokens + devices <= 1);
            }
            Change::Disabled => store.set_user_disabled_at(user, Some(now)).await.unwrap(),
            Change::PasskeyDue => {
                let key = crate::passkey::UserPasskey {
                    id: "made-up-key".into(),
                    user_id: user.clone(),
                    credential_id: "made up".into(),
                    nickname: "made up".into(),
                    passkey_json: "{}".into(),
                    created_at_ms: now,
                    last_used_at_ms: None,
                };
                store.insert_user_passkey(&key).await.unwrap();
                // The last proof is older than the shortest interval.
                store
                    .touch_user_session_passkey_verified(
                        &crate::admin::hex_sha256(b"made-up-cookie"),
                        now - 90 * 60_000,
                    )
                    .await
                    .unwrap();
                let hour = crate::passkey::PASSKEY_REAUTH_INTERVALS_MS[0];
                store
                    .set_user_passkey_reauth(user, true, hour)
                    .await
                    .unwrap();
            }
            Change::NoAnswer => store.close_control_reads_for_test().await,
        }
    }

    fn headers(&self, method: &str, path: &str) -> HeaderMap {
        use Credential as C;
        let mut headers = HeaderMap::new();
        let (name, value) = match self.credential {
            C::None => return headers,
            C::Cookie | C::LateCookie | C::AutomationCookie | C::OldPrimary => {
                (header::COOKIE, cookie("made-up-cookie"))
            }
            C::Unknown => (header::COOKIE, cookie("never-issued")),
            C::Token | C::LateToken => {
                (header::AUTHORIZATION, "Bearer cow_made-up-token".to_owned())
            }
            C::Device | C::DeviceOfAnother | C::ProofForAnotherPath | C::Automation => {
                let token = self.device_token.as_deref().unwrap();
                let signed = match self.credential {
                    C::ProofForAnotherPath => "/api/another",
                    _ => path,
                };
                let now = auth_now_ms();
                for (name, value) in crate::client_auth::signed_proof_headers(
                    &self.key, DEVICE, token, method, signed, now,
                )
                .unwrap()
                {
                    let name = header::HeaderName::from_bytes(name.as_bytes()).unwrap();
                    headers.insert(name, value.parse().unwrap());
                }
                (header::AUTHORIZATION, format!("Bearer {token}"))
            }
        };
        headers.insert(name, value.parse().unwrap());
        headers
    }

    /// What each request gets: a refusal, or who it is for the handler.
    async fn answers(self: Arc<Self>) -> Value {
        let world = Arc::clone(&self);
        let handler = |request: axum::extract::Request| async move {
            let who = request.extensions().get::<AuthenticatedProductRequest>();
            let who = who.map_or_else(
                || "passes without a user".to_owned(),
                |who| {
                    format!(
                        "passes as {} by {:?}, session {}, device {}",
                        who.principal.username,
                        who.caller,
                        who.cookie_session.is_some(),
                        who.device_identity.is_some(),
                    )
                },
            );
            (StatusCode::OK, who)
        };
        let app = Router::new().fallback(handler).layer(middleware::from_fn(
            move |request: axum::extract::Request, next: Next| {
                let world = Arc::clone(&world);
                async move {
                    let h = &world.h;
                    enforce_product_api_with_state(
                        ProductApiEnforcement {
                            product_auth_enabled: true,
                            store: Some(&h.store),
                            hub: &h.hub,
                            device_access: &h.devices,
                            product_authentication: &h.authentication,
                            public_origins: &[],
                        },
                        "127.0.0.1:1".parse().unwrap(),
                        request,
                        next,
                    )
                    .await
                }
            },
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::new();
        let mut answers = serde_json::Map::new();
        for (method, path, foreign) in REQUESTS {
            let origin = if foreign {
                "https://elsewhere.invalid".to_owned()
            } else {
                format!("http://{address}")
            };
            let response = client
                .request(method.parse().unwrap(), format!("http://{address}{path}"))
                .headers(self.headers(method, path))
                .header(header::ORIGIN, origin)
                .send()
                .await
                .unwrap();
            let status = response.status().as_u16();
            let text = response.text().await.unwrap();
            let name = format!(
                "{method} {path}{}",
                if foreign { " from elsewhere" } else { "" }
            );
            answers.insert(name, json!(format!("{status} {text}").trim_end()));
        }
        server.abort();
        Value::Object(answers)
    }
}

async fn decisions() -> Value {
    use Change as H;
    use Credential as C;
    let mut cases = Vec::new();
    for credential in [
        C::None,
        C::Unknown,
        C::LateCookie,
        C::OldPrimary,
        C::LateToken,
        C::DeviceOfAnother,
        C::ProofForAnotherPath,
    ] {
        cases.push((credential, H::Nothing));
    }
    for credential in [
        C::Cookie,
        C::AutomationCookie,
        C::Token,
        C::Device,
        C::Automation,
    ] {
        for change in [
            H::Nothing,
            H::Revoked,
            H::RevokedByAnother,
            H::Disabled,
            H::PasskeyDue,
            H::NoAnswer,
        ] {
            cases.push((credential, change));
        }
    }
    let mut all = serde_json::Map::new();
    for role in [AdminRole::Viewer, AdminRole::Operator, AdminRole::Owner] {
        for &(credential, change) in &cases {
            // The role decides after the credential, so one role shows each change.
            if role != AdminRole::Viewer && !matches!(change, H::Nothing) {
                continue;
            }
            let world = World::new(credential, role).await;
            world.change(change).await;
            let name = format!("{role:?}: {credential:?}, {change:?}");
            all.insert(name, Arc::new(world).answers().await);
        }
    }
    Value::Object(all)
}

#[tokio::test]
async fn requests_are_admitted_as_recorded() {
    let all = decisions().await;
    let text = all.to_string();
    for kind in ["200 passes as", "401", "403", "404", "428", "503"] {
        assert!(text.contains(&format!("\"{kind}")), "no case gives {kind}");
    }
    for kind in ["passkey", "primary"] {
        let kind = format!("\\\"kind\\\":\\\"{kind}\\\"");
        assert!(text.contains(&kind), "no case asks for {kind}");
    }
    if std::env::var_os("RECORD_AUTH").is_some() {
        std::fs::write(FILE, serde_json::to_string_pretty(&all).unwrap() + "\n").unwrap();
        return;
    }
    let before: Value = serde_json::from_str(include_str!("auth_decisions_tests.json")).unwrap();
    for (name, now) in all.as_object().unwrap() {
        assert_eq!(now, &before[name], "{name}");
    }
    assert_eq!(all, before);
}
