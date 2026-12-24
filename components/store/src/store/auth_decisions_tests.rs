//! What the Store answers about a sign-in, for a credential that is good,
//! unknown, expired, revoked or of somebody else. Recorded before the auth rows
//! got a source of their own; a changed line is a changed decision. All names
//! are made up. Record on purpose with `RECORD_AUTH=1`.
use super::*;
use serde_json::{Value, json};
use std::fmt::Debug;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/store/auth_decisions_tests.json"
);
const HOUR: i64 = 3_600_000;

struct Book {
    store: Store,
    now: i64,
    steps: Vec<Value>,
}

/// The name of a sign-in; a short one is refused.
fn signed_in(name: &str) -> String {
    format!("made-up-sign-in-{name}")
}

fn id(letter: &str) -> String {
    letter.repeat(32)
}

impl Book {
    async fn open(url: &str, root: &std::path::Path) -> Self {
        let store = Store::connect(url, root.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        for (letter, name) in [("a", "ann"), ("b", "bob")] {
            store.insert_user(&user(letter, name, now)).await.unwrap();
        }
        Self {
            store,
            now,
            steps: Vec::new(),
        }
    }

    /// The answer, or only that there was none: a text names its database.
    async fn step<T: Debug>(&mut self, what: &str, answer: impl Future<Output = Result<T>>) {
        let answer = match answer.await {
            Ok(value) => format!("{value:?}"),
            Err(_) => "refused".into(),
        };
        let state = self.state().await;
        self.steps
            .push(json!({"step": what, "answer": answer, "then": state}));
    }

    /// Every credential as the callers read it.
    async fn state(&self) -> Value {
        let (store, now) = (&self.store, self.now);
        let mut all = serde_json::Map::new();
        for letter in ["a", "b"] {
            let user = id(letter);
            let row = store.user_by_id(&user).await.unwrap();
            let policy = store.user_passkey_policy(&user).await.unwrap();
            let sessions = store.list_user_sessions_for_user(&user, now).await.unwrap();
            let tokens = store.list_user_api_tokens_for_user(&user).await.unwrap();
            let devices = store.list_user_devices_for_user(&user).await.unwrap();
            let keys = store.list_user_passkeys(&user).await.unwrap();
            let clients = store
                .list_active_clients_for_user(&user, now)
                .await
                .unwrap();
            let mut sessions: Vec<_> = sessions.iter().map(|s| s.session_id.clone()).collect();
            sessions.sort();
            let mut tokens: Vec<_> = tokens
                .iter()
                .map(|t| format!("{} revoked {}", t.name, t.revoked_at_ms.is_some()))
                .collect();
            tokens.sort();
            let mut devices: Vec<_> = devices
                .iter()
                .map(|d| format!("{} revoked {}", d.name, d.revoked_at_ms.is_some()))
                .collect();
            devices.sort();
            all.insert(
                letter.into(),
                json!({
                    "disabled": row.map(|row| row.disabled_at_ms.is_some()),
                    "passkeys": policy.map(|p| json!([p.enabled, p.reauth_after_ms, p.passkey_count,
                        p.last_step_up_at_ms.is_some()])),
                    "keys": keys.iter().map(|k| k.nickname.clone()).collect::<Vec<_>>(),
                    "sessions": sessions, "tokens": tokens, "devices": devices,
                    "clients": clients.iter().map(|c| c.client_id.clone()).collect::<Vec<_>>(),
                }),
            );
        }
        Value::Object(all)
    }

    fn session(&self, name: &str, letter: &str, ends: i64) -> ProductUserSession {
        ProductUserSession {
            token_hash: format!("hash of {name}"),
            session_id: signed_in(name),
            user_id: id(letter),
            client_kind: "browser".into(),
            principal_class: "human".into(),
            created_at_ms: self.now - HOUR,
            expires_at_ms: self.now + ends,
            last_seen_at_ms: self.now - HOUR,
            user_agent: None,
            passkey_verified_at_ms: None,
            primary_authenticated_at_ms: self.now - HOUR,
            primary_auth_method: Some("password".into()),
            revoked_at_ms: None,
            revoke_reason: None,
            auth_provider_id: None,
            auth_issuer: None,
            auth_subject: None,
            auth_sid: None,
            id_token_ciphertext: None,
        }
    }

    fn oidc(&self, name: &str, letter: &str, subject: &str, sid: &str) -> ProductUserSession {
        ProductUserSession {
            auth_provider_id: Some("cardea".into()),
            auth_issuer: Some("https://issuer.invalid".into()),
            auth_subject: Some(subject.into()),
            auth_sid: Some(sid.into()),
            primary_auth_method: Some("cardea".into()),
            ..self.session(name, letter, HOUR)
        }
    }

    fn token(&self, name: &str, letter: &str, mark: &str, ends: Option<i64>) -> ProductApiToken {
        ProductApiToken {
            id: id(mark),
            user_id: id(letter),
            name: name.into(),
            token_prefix: "made up".into(),
            token_hash: format!("hash of {name}"),
            created_at_ms: self.now,
            expires_at_ms: ends.map(|ends| self.now + ends),
            last_used_at_ms: None,
            revoked_at_ms: None,
        }
    }

    fn device(&self, name: &str, letter: &str, mark: &str) -> ProductDevice {
        ProductDevice {
            id: id(mark),
            user_id: id(letter),
            name: name.into(),
            public_key: crate::client_auth::public_key_to_base64(
                &crate::client_auth::new_signing_key().unwrap(),
            ),
            created_at_ms: self.now,
            last_used_at_ms: None,
            revoked_at_ms: None,
        }
    }

    fn refresh(&self, name: &str, mark: &str, ends: i64) -> ProductDeviceRefreshToken {
        ProductDeviceRefreshToken {
            token_hash: format!("hash of {name}"),
            device_id: id(mark),
            family_id: id(mark),
            created_at_ms: self.now - 2 * HOUR,
            expires_at_ms: self.now + ends,
            used_at_ms: None,
            revoked_at_ms: None,
        }
    }
}

fn user(letter: &str, name: &str, now: i64) -> ProductUser {
    ProductUser {
        id: id(letter),
        username: name.into(),
        password_algo: "argon2id".into(),
        password_hash: "made up".into(),
        created_at_ms: now,
        updated_at_ms: now,
        disabled_at_ms: None,
    }
}

fn passkey(letter: &str, name: &str, now: i64) -> crate::passkey::UserPasskey {
    crate::passkey::UserPasskey {
        id: name.into(),
        user_id: id(letter),
        credential_id: format!("credential {name}"),
        nickname: name.into(),
        passkey_json: "{}".into(),
        created_at_ms: now,
        last_used_at_ms: None,
    }
}

/// A sign-in as a request reads it: whose it is, and whether it still counts.
fn found(session: Option<ProductUserSession>, now: i64) -> Option<(String, bool, bool, bool)> {
    session.map(|s| {
        (
            s.user_id[..1].into(),
            s.expires_at_ms <= now,
            s.revoked_at_ms.is_some(),
            s.passkey_verified_at_ms.is_some(),
        )
    })
}

#[allow(clippy::too_many_lines)] // one recorded sequence of steps
async fn sessions(b: &mut Book) {
    let (s, now) = (b.store.clone(), b.now);
    let (a, z) = (id("a"), id("b"));
    for (name, letter, ends) in [
        ("good", "a", HOUR),
        ("late", "a", -HOUR),
        ("other", "b", HOUR),
    ] {
        let row = b.session(name, letter, ends);
        b.step(&format!("sign in {name}"), s.insert_user_session(&row))
            .await;
    }
    let nobody = b.session("nobody", "c", HOUR);
    b.step("sign in an unknown user", s.insert_user_session(&nobody))
        .await;
    let twice = b.session("good", "b", HOUR);
    b.step("sign in with a used name", s.insert_user_session(&twice))
        .await;
    for name in ["good", "late", "other", "none"] {
        let hash = format!("hash of {name}");
        b.step(&format!("read {name}"), async {
            Ok(found(s.user_session_by_token_hash(&hash).await?, now))
        })
        .await;
    }
    for name in ["good", "none"] {
        let hash = format!("hash of {name}");
        b.step(
            &format!("passkey proof on {name}"),
            s.touch_user_session_passkey_verified(&hash, now),
        )
        .await;
        b.step(
            &format!("activity on {name}"),
            s.touch_user_session_activity(&hash, now),
        )
        .await;
        b.step(&format!("read {name} after proof"), async {
            Ok(found(s.user_session_by_token_hash(&hash).await?, now))
        })
        .await;
    }
    b.step(
        "revoke good as the other user",
        s.revoke_user_session_for_user(&z, &signed_in("good"), "logout", now),
    )
    .await;
    // A rotation keeps the sign-in and changes its cookie.
    let renewed = |b: &Book, cookie: &str, name: &str, letter: &str| ProductUserSession {
        token_hash: format!("hash of {cookie}"),
        ..b.session(name, letter, HOUR)
    };
    let next = renewed(b, "next", "good", "a");
    b.step(
        "rotate good without a passkey rule",
        s.rotate_user_session("hash of good", &next),
    )
    .await;
    let hour = crate::passkey::PASSKEY_REAUTH_INTERVALS_MS[0];
    for letter in ["a", "b"] {
        s.insert_user_passkey(&passkey(letter, &format!("key {letter}"), now))
            .await
            .unwrap();
        s.set_user_passkey_reauth(&id(letter), true, hour)
            .await
            .unwrap();
    }
    b.step("rotate good", s.rotate_user_session("hash of good", &next))
        .await;
    for name in ["good", "next"] {
        let hash = format!("hash of {name}");
        b.step(&format!("read {name} after rotation"), async {
            Ok(found(s.user_session_by_token_hash(&hash).await?, now))
        })
        .await;
    }
    let again = renewed(b, "again", "good", "a");
    b.step(
        "rotate with the old cookie",
        s.rotate_user_session("hash of good", &again),
    )
    .await;
    let foreign = renewed(b, "foreign", "good", "b");
    b.step(
        "rotate to the other user",
        s.rotate_user_session("hash of next", &foreign),
    )
    .await;
    b.step(
        "replace for the other user",
        s.replace_user_session("hash of next", &foreign),
    )
    .await;
    let replaced = renewed(b, "replaced", "good", "a");
    b.step(
        "replace next",
        s.replace_user_session("hash of next", &replaced),
    )
    .await;
    for what in ["revoke as the owner", "revoke as the owner again"] {
        b.step(
            what,
            s.revoke_user_session_for_user(&a, &signed_in("good"), "logout", now),
        )
        .await;
    }
    b.step(
        "passkey proof on a revoked one",
        s.touch_user_session_passkey_verified("hash of replaced", now),
    )
    .await;
    b.step(
        "rotate a revoked one",
        s.rotate_user_session("hash of replaced", &again),
    )
    .await;
    b.step(
        "replace a revoked one",
        s.replace_user_session("hash of replaced", &again),
    )
    .await;
    b.step("sign out other", s.delete_user_session("hash of other"))
        .await;
    b.step("read other after sign-out", async {
        Ok(found(
            s.user_session_by_token_hash("hash of other").await?,
            now,
        ))
    })
    .await;
}

async fn admission(b: &mut Book) {
    let s = b.store.clone();
    let (a, now) = (id("a"), b.now);
    for (name, limit, enforce, newest) in [
        ("one", 2, true, false),
        ("two", 2, true, false),
        ("three", 2, true, false),
        ("observed", 2, false, false),
        ("over", 2, true, false),
        ("newest", 2, true, true),
        ("no limit", 0, true, false),
    ] {
        let mut row = b.session(name, "a", HOUR);
        row.last_seen_at_ms += i64::try_from(b.steps.len()).unwrap();
        b.step(
            &format!("admit {name}"),
            s.admit_user_session(&row, limit, enforce, newest),
        )
        .await;
    }
    let nobody = b.session("nobody", "c", HOUR);
    b.step(
        "admit an unknown user",
        s.admit_user_session(&nobody, 2, true, false),
    )
    .await;
    b.step(
        "cap the lifetime",
        s.cap_user_session_expiry(&a, now + 1_000),
    )
    .await;
    b.step("read newest after the cap", async {
        let row = s.user_session_by_token_hash("hash of newest").await?;
        Ok(row.map(|row| row.expires_at_ms - now))
    })
    .await;
    b.step("sign out everywhere", s.delete_user_sessions_for_user(&a))
        .await;
}

async fn oidc(b: &mut Book) {
    let s = b.store.clone();
    let now = b.now;
    for row in [
        b.oidc("first", "a", "ann", "sid-1"),
        b.oidc("second", "a", "ann", "sid-2"),
        b.oidc("foreign", "b", "bob", "sid-3"),
        b.session("password", "a", HOUR),
    ] {
        b.step(
            &format!("sign in {}", row.session_id),
            s.insert_user_session(&row),
        )
        .await;
    }
    let issuer = "https://issuer.invalid";
    for (what, provider, from, subject, sid, jti) in [
        ("another provider", "other", issuer, Some("ann"), None, "j1"),
        (
            "another issuer",
            "cardea",
            "https://x.invalid",
            Some("ann"),
            None,
            "j2",
        ),
        ("one session", "cardea", issuer, None, Some("sid-1"), "j3"),
        (
            "the same message",
            "cardea",
            issuer,
            None,
            Some("sid-1"),
            "j3",
        ),
        (
            "a session of another subject",
            "cardea",
            issuer,
            Some("ann"),
            Some("sid-3"),
            "j4",
        ),
        ("the subject", "cardea", issuer, Some("ann"), None, "j5"),
        ("nobody named", "cardea", issuer, None, None, "j6"),
    ] {
        b.step(
            &format!("provider signs out {what}"),
            s.apply_oidc_backchannel_logout(provider, from, subject, sid, jti, now + HOUR, now),
        )
        .await;
    }
    b.step(
        "revoke by provider",
        s.revoke_user_sessions_for_provider(&id("b"), "cardea", "unlinked", now),
    )
    .await;
}

async fn tokens(b: &mut Book) {
    let s = b.store.clone();
    let now = b.now;
    for (name, letter, mark, ends) in [
        ("good", "a", "1", Some(HOUR)),
        ("late", "a", "2", Some(-HOUR)),
        ("endless", "a", "3", None),
        ("other", "b", "4", Some(HOUR)),
        ("nobody", "c", "5", None),
    ] {
        let row = b.token(name, letter, mark, ends);
        b.step(&format!("issue {name}"), s.insert_user_api_token(&row))
            .await;
    }
    b.step(
        "revoke good as the other user",
        s.revoke_user_api_token_for_user(&id("b"), &id("1")),
    )
    .await;
    b.step(
        "revoke good",
        s.revoke_user_api_token_for_user(&id("a"), &id("1")),
    )
    .await;
    b.step(
        "revoke good again",
        s.revoke_user_api_token_for_user(&id("a"), &id("1")),
    )
    .await;
    b.step(
        "use a revoked one",
        s.touch_user_api_token_last_used(&id("1"), now),
    )
    .await;
    for name in ["good", "late", "endless", "other", "nobody", "none"] {
        let hash = format!("hash of {name}");
        b.step(&format!("read {name}"), async {
            Ok(s.user_api_token_by_hash(&hash).await?.map(|t| {
                (
                    t.user_id[..1].to_owned(),
                    t.revoked_at_ms.is_some(),
                    t.expires_at_ms.map(|at| at <= now),
                )
            }))
        })
        .await;
    }
    b.step(
        "revoke all of the user",
        s.revoke_user_api_tokens_for_user(&id("a")),
    )
    .await;
}

#[allow(clippy::too_many_lines)] // one recorded sequence of steps
async fn devices(b: &mut Book) {
    let s = b.store.clone();
    let now = b.now;
    for (name, letter, mark, limit, enforce) in [
        ("phone", "a", "1", 2, true),
        ("laptop", "a", "2", 2, true),
        ("tablet", "a", "3", 2, true),
        ("spare", "a", "4", 2, false),
        ("theirs", "b", "5", 2, true),
        ("nobodys", "c", "6", 2, true),
    ] {
        let (row, refresh) = (b.device(name, letter, mark), b.refresh(name, mark, HOUR));
        b.step(
            &format!("admit {name}"),
            s.admit_user_device(&row, &refresh, limit, enforce),
        )
        .await;
    }
    let read = |hash: String| {
        let s = s.clone();
        async move {
            Ok(s.user_device_refresh_by_hash(&hash).await?.map(|(d, r)| {
                (
                    d.name,
                    d.revoked_at_ms.is_some(),
                    r.used_at_ms.is_some(),
                    r.revoked_at_ms.is_some(),
                    r.expires_at_ms <= now,
                )
            }))
        }
    };
    let second = b.refresh("phone 2", "1", HOUR);
    b.step(
        "refresh the phone",
        s.rotate_user_device_refresh("hash of phone", &second, now),
    )
    .await;
    let third = b.refresh("phone 3", "1", HOUR);
    b.step(
        "replay the old one",
        s.rotate_user_device_refresh("hash of phone", &third, now),
    )
    .await;
    b.step(
        "refresh with an unknown one",
        s.rotate_user_device_refresh("hash of none", &third, now),
    )
    .await;
    for name in ["phone", "phone 2", "phone 3", "none"] {
        b.step(&format!("read {name}"), read(format!("hash of {name}")))
            .await;
    }
    b.step(
        "revoke the phone as the other user",
        s.revoke_user_device_for_user(&id("b"), &id("1"), now),
    )
    .await;
    b.step(
        "revoke the phone",
        s.revoke_user_device_for_user(&id("a"), &id("1"), now),
    )
    .await;
    b.step(
        "revoke the phone again",
        s.revoke_user_device_for_user(&id("a"), &id("1"), now),
    )
    .await;
    b.step("read phone 2 after that", read("hash of phone 2".into()))
        .await;
    b.step(
        "refresh a revoked device",
        s.rotate_user_device_refresh("hash of phone 2", &third, now),
    )
    .await;
    b.step(
        "use a revoked device",
        s.touch_user_device_last_used(&id("1"), now),
    )
    .await;
    let old = b.refresh("old", "2", -HOUR);
    b.step(
        "refresh the laptop to a late one",
        s.rotate_user_device_refresh("hash of laptop", &old, now),
    )
    .await;
    let fresh = b.refresh("fresh", "2", HOUR);
    b.step(
        "refresh with a late one",
        s.rotate_user_device_refresh("hash of old", &fresh, now),
    )
    .await;
    b.step("revoke by the device", s.revoke_user_device(&id("5"), now))
        .await;
    b.step(
        "revoke all of the user",
        s.revoke_user_devices_for_user(&id("a"), now),
    )
    .await;
    for (cookie, hash, at) in [
        ("cookie", "bound", now),
        ("another", "bound", now),
        ("cookie", "bound", now + HOUR),
        ("cookie", "unbound", now),
    ] {
        if at == now && cookie == "cookie" && hash == "bound" {
            for key in ["first key", "second key"] {
                b.step(
                    &format!("bind to the {key}"),
                    s.bind_browser_device(cookie, hash, key, now, now + HOUR),
                )
                .await;
            }
        }
        b.step(
            &format!(
                "bound device of {cookie} {hash} after {} h",
                (at - now) / HOUR
            ),
            s.browser_device_key(cookie, hash, at),
        )
        .await;
    }
}

#[allow(clippy::too_many_lines)] // one recorded sequence of steps
async fn passkeys(b: &mut Book) {
    let s = b.store.clone();
    let now = b.now;
    let (a, z) = (id("a"), id("b"));
    let hour = crate::passkey::PASSKEY_REAUTH_INTERVALS_MS[0];
    b.step(
        "ask for a passkey without one",
        s.set_user_passkey_reauth(&a, true, hour),
    )
    .await;
    for (letter, name) in [
        ("a", "key"),
        ("a", "spare"),
        ("b", "theirs"),
        ("c", "nobodys"),
    ] {
        b.step(
            &format!("register {name}"),
            s.insert_user_passkey(&passkey(letter, name, now)),
        )
        .await;
    }
    b.step(
        "ask for a passkey",
        s.set_user_passkey_reauth(&a, true, hour),
    )
    .await;
    b.step(
        "ask at an odd interval",
        s.set_user_passkey_reauth(&a, true, 7),
    )
    .await;
    b.step("note a step-up", s.touch_user_last_step_up(&a, now))
        .await;
    b.step(
        "use a key as another user",
        s.update_user_passkey(&z, "key", "{\"n\":1}", now),
    )
    .await;
    b.step(
        "use a key",
        s.update_user_passkey(&a, "key", "{\"n\":1}", now),
    )
    .await;
    b.step(
        "remove a key as another user",
        s.delete_user_passkey(&z, "key"),
    )
    .await;
    b.step("remove a key", s.delete_user_passkey(&a, "key"))
        .await;
    b.step("remove the last key", s.delete_user_passkey(&a, "spare"))
        .await;
    let mut admin = passkey("a", "console", now);
    admin.user_id = "owner".into();
    b.step("register for the console", s.insert_admin_passkey(&admin))
        .await;
    for account in ["owner", "guest"] {
        b.step(
            &format!("count for {account}"),
            s.count_admin_passkeys(account),
        )
        .await;
        b.step(&format!("list for {account}"), async {
            let keys = s.list_admin_passkeys(account).await?;
            Ok(keys.into_iter().map(|key| key.nickname).collect::<Vec<_>>())
        })
        .await;
    }
    b.step(
        "remove from the console as another",
        s.delete_admin_passkey("guest", "console"),
    )
    .await;
    b.step(
        "remove from the console",
        s.delete_admin_passkey("owner", "console"),
    )
    .await;
    let zeros = "0".repeat(64);
    let ceremony = crate::passkey::ExternalPasskeyCeremonyRecord {
        transaction_hash: "0".repeat(64),
        ceremony_json: "{}".into(),
        expires_at_ms: now + HOUR,
        created_at_ms: now,
    };
    b.step(
        "start a ceremony",
        s.upsert_external_passkey_ceremony(&ceremony),
    )
    .await;
    for (what, hash, at) in [
        ("the ceremony", zeros.as_str(), now),
        ("the ceremony too late", zeros.as_str(), now + 2 * HOUR),
        ("another ceremony", "hash of none", now),
    ] {
        b.step(&format!("read {what}"), async {
            let row = s.external_passkey_ceremony(hash, at).await?;
            Ok(row.is_some())
        })
        .await;
    }
}

async fn users(b: &mut Book) {
    let s = b.store.clone();
    let now = b.now;
    for (name, mark) in [("a", "1"), ("b", "2")] {
        s.insert_user_session(&b.session(name, name, HOUR))
            .await
            .unwrap();
        s.insert_user_api_token(&b.token(name, name, mark, None))
            .await
            .unwrap();
        let (device, refresh) = (
            b.device(name, name, mark),
            b.refresh(&format!("d{name}"), mark, HOUR),
        );
        s.insert_user_device(&device, &refresh).await.unwrap();
    }
    b.step("add a used name", s.insert_user(&user("c", "ann", now)))
        .await;
    for name in ["ann", "ANN", "carl"] {
        b.step(&format!("find {name}"), async {
            Ok(s.user_by_username(name).await?.map(|user| user.username))
        })
        .await;
    }
    b.step(
        "change a password",
        s.update_user_password(&id("a"), "argon2id", "made up 2"),
    )
    .await;
    b.step(
        "change the password of nobody",
        s.update_user_password(&id("c"), "argon2id", "made up"),
    )
    .await;
    b.step("disable", s.set_user_disabled_at(&id("b"), Some(now)))
        .await;
    b.step("admit a disabled user", {
        let row = b.session("disabled", "b", HOUR);
        let s = s.clone();
        async move { s.admit_user_session(&row, 5, true, false).await }
    })
    .await;
    b.step("enable", s.set_user_disabled_at(&id("b"), None))
        .await;
}

async fn clients(b: &mut Book) {
    let s = b.store.clone();
    let now = b.now;
    for name in ["a", "b"] {
        s.insert_user_session(&b.session(name, name, HOUR))
            .await
            .unwrap();
    }
    let claim = |client: &str, letter: &str| ActiveClientClaim {
        client_id: format!("made-up-client-{client}"),
        user_id: Some(id(letter)),
        principal_class: "human".into(),
        session_id: Some(signed_in(letter)),
        client_kind: "browser".into(),
        now_ms: now,
        lease_ms: HOUR,
        reservation_ms: 1_000,
        per_user_limit: 1,
        service_limit: 2,
        automation_limit: 1,
        enforce: true,
    };
    // Times and numbers of a lease differ from run to run.
    let brief = |answer: ActiveClientAdmission| match answer {
        ActiveClientAdmission::Granted {
            capacity,
            observed_overflow,
            ..
        } => {
            format!("granted {capacity:?} {observed_overflow}")
        }
        ActiveClientAdmission::Waiting {
            position, capacity, ..
        } => {
            format!("waits as {position} {capacity:?}")
        }
    };
    let mut fence = 0;
    for (client, letter) in [("tab", "a"), ("tab-2", "a"), ("theirs", "b")] {
        let claimed = s.claim_active_client(&claim(client, letter)).await;
        if let (Ok(ActiveClientAdmission::Granted { lease, .. }), "tab") = (&claimed, client) {
            fence = lease.fencing_token;
        }
        b.step(&format!("open {client}"), async { claimed.map(brief) })
            .await;
    }
    b.step(
        "beat with a wrong number",
        s.heartbeat_active_client("made-up-client-tab", fence + 1_000, now, HOUR),
    )
    .await;
    b.step(
        "beat",
        s.heartbeat_active_client("made-up-client-tab", fence, now, HOUR),
    )
    .await;
    let release = |fencing_token| ActiveClientRelease {
        client_id: "made-up-client-tab",
        fencing_token,
        reason: "closed",
        now_ms: now,
        reservation_ms: 1_000,
        per_user_limit: 1,
    };
    b.step(
        "close as the other user",
        s.release_active_client_for_user(&id("b"), &release(fence)),
    )
    .await;
    b.step(
        "close with a wrong number",
        s.release_active_client(&release(fence + 1_000)),
    )
    .await;
    b.step(
        "close",
        s.release_active_client_for_user(&id("a"), &release(fence)),
    )
    .await;
    b.step(
        "sign out the other user",
        s.revoke_user_session_for_user(&id("b"), &signed_in("b"), "logout", now),
    )
    .await;
}

async fn push(b: &mut Book) {
    use super::task_notifications::StoredSubscription;
    let s = b.store.clone();
    let now = b.now;
    let row = |mark: &str, letter: &str, key: &str| StoredSubscription {
        endpoint_sha256: format!("hash of {mark}"),
        endpoint: format!("https://push.invalid/{mark}"),
        owner_user_id: id(letter),
        p256dh: format!("made up {key}"),
        auth: "made up".into(),
        preferences: "{}".into(),
    };
    let list = |letter: &'static str| {
        let s = s.clone();
        async move {
            let mut all: Vec<_> = s
                .web_push_subscriptions(&id(letter))
                .await?
                .into_iter()
                .map(|row| row.endpoint)
                .collect();
            all.sort();
            Ok(all)
        }
    };
    for (mark, letter, key, session) in [
        ("phone", "a", "one", Some("signed in")),
        ("laptop", "a", "one", None),
        ("phone", "b", "two", Some("theirs")),
        ("tablet", "a", "one", Some("signed in")),
    ] {
        b.step(
            &format!("subscribe the {mark} for {letter}"),
            s.upsert_web_push_subscription(&row(mark, letter, key), session, now),
        )
        .await;
        b.step("of a", list("a")).await;
        b.step("of b", list("b")).await;
    }
    for generation in [1, 2] {
        b.step(
            &format!("a late answer for generation {generation}"),
            s.remove_web_push_subscription_if_generation("hash of phone", generation),
        )
        .await;
    }
    b.step(
        "sign out",
        s.remove_web_push_subscriptions_of_session("signed in"),
    )
    .await;
    b.step("of a after sign-out", list("a")).await;
    b.step(
        "unsubscribe",
        s.remove_web_push_subscription("hash of laptop"),
    )
    .await;
    b.step("read it", async {
        Ok(s.web_push_subscription("hash of laptop").await?.is_some())
    })
    .await;
    b.step("of a at the end", list("a")).await;
}

/// Each part starts with an empty Store of its own.
macro_rules! parts {
    ($($part:ident),* $(,)?) => {
        const PARTS: &[&str] = &[$(stringify!($part)),*];
        async fn play(part: &str, book: &mut Book) {
            match part {
                $(stringify!($part) => $part(book).await,)*
                _ => unreachable!(),
            }
        }
    };
}
parts!(
    sessions, admission, oidc, tokens, devices, passkeys, users, clients, push
);

/// The same answers from `auth.sqlite3`. The rows left behind are poisoned, so an
/// answer from them would show.
#[tokio::test]
async fn sign_ins_are_answered_from_their_own_file_as_recorded() {
    // Push subscriptions still use the main Store, see "Moving auth".
    for part in PARTS.iter().filter(|part| **part != "push") {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("matrix.sqlite3");
        let url = format!("sqlite://{}", main.display());
        let mut book = Book::open(&url, root.path()).await;
        super::auth::place::move_for_test(&book.store, &main).await;
        for poison in [
            "DROP TRIGGER users_moved_update",
            "UPDATE users SET password_hash='poison', disabled_at_ms=1, last_step_up_at_ms=1",
            "INSERT INTO cardea_operation_capacity VALUES(1,4096)
             ON CONFLICT DO UPDATE SET retained=4096",
        ] {
            let _ = book.store.execute_for_test(poison).await;
        }
        play(part, &mut book).await;
        compare(part, &Value::Array(book.steps));
    }
}

async fn decisions() -> Value {
    let mut all = serde_json::Map::new();
    for part in PARTS {
        let root = tempfile::tempdir().unwrap();
        let mut book = Book::open("sqlite::memory:", root.path()).await;
        play(part, &mut book).await;
        all.insert((*part).into(), Value::Array(book.steps));
    }
    Value::Object(all)
}

fn compare(part: &str, now: &Value) {
    let before: Value = serde_json::from_str(include_str!("auth_decisions_tests.json")).unwrap();
    let (now, before) = (now.as_array().unwrap(), before[part].as_array().unwrap());
    for (now, before) in now.iter().zip(before) {
        assert_eq!(now, before, "{part}");
    }
    assert_eq!(now.len(), before.len(), "{part}");
}

#[tokio::test]
async fn sign_ins_are_answered_as_recorded() {
    let all = decisions().await;
    if std::env::var_os("RECORD_AUTH").is_some() {
        std::fs::write(FILE, serde_json::to_string_pretty(&all).unwrap() + "\n").unwrap();
        return;
    }
    for part in PARTS {
        compare(part, &all[*part]);
    }
}

/// One database for all parts, so each part removes what it wrote.
#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_sign_ins_are_answered_as_recorded() {
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL").unwrap();
    for part in PARTS {
        let root = tempfile::tempdir().unwrap();
        let mut book = Book::open(&url, root.path()).await;
        play(part, &mut book).await;
        compare(part, &Value::Array(book.steps));
        for table in [
            "web_push_subscriptions",
            "browser_device_bindings",
            "active_client_leases",
            "capacity_waiters",
            "external_passkey_ceremonies",
            "admin_passkeys",
            "oidc_logout_jtis",
            "users",
        ] {
            let _ = book
                .store
                .execute_for_test(&format!("DELETE FROM {table}"))
                .await;
        }
    }
}
