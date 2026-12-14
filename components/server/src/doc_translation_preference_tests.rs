//! Document translation preferences are owner-only and their account and
//! Machine references are validated against the caller (req-9d4t6f).
use serde_json::{Value, json};

use crate::core::SessionOrigin;
use crate::server::preferences::update_value;
use crate::store::preferences::{DOC_TRANSLATION_SCOPE, PreferenceChange, person_only_scope};
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use crate::store::{ProductUser, Store};

const OWNER: &str = "33333333333333333333333333333333";
const OTHER: &str = "44444444444444444444444444444444";

async fn user(store: &Store, id: &str) {
    store
        .insert_user(&ProductUser {
            id: id.into(),
            username: format!("translation-{id}"),
            password_algo: "disabled".into(),
            password_hash: "!test-login-disabled".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
}

async fn account(store: &Store, owner: &str, provider: &str, label: &str) -> String {
    let revision = store.provider_accounts(owner).await.unwrap().revision;
    let MutationResult::Applied(created) = store
        .mutate_provider_accounts(
            owner,
            &format!("create-{owner}-{provider}-{}", label.len()),
            &Mutation {
                expected_revision: revision,
                change: Change::Create {
                    provider_id: provider.into(),
                    label: label.into(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("create {provider}")
    };
    created.account_id.as_str().to_owned()
}

#[tokio::test]
async fn doc_translation_preferences_are_person_only_and_validated() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", data.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    user(&store, OWNER).await;
    user(&store, OTHER).await;
    let codex = account(&store, OWNER, "codex", "OpenAI · Pika").await;
    let claude = account(&store, OWNER, "claude-code", "Personal").await;
    let foreign = account(&store, OTHER, "codex", "Not mine").await;
    let enrollment = store
        .create_machine_enrollment("ovh", "OVH", 60)
        .await
        .unwrap();
    let key = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [29_u8; 32]);
    store
        .consume_machine_enrollment(&enrollment, &format!("ssh-ed25519 {key}"), &key)
        .await
        .unwrap();
    let state = crate::session_task_stop_tests::app_state(store.clone(), data.path()).await;
    let revision = || async {
        store
            .preferences(OWNER, DOC_TRANSLATION_SCOPE)
            .await
            .unwrap()
            .unwrap()
            .revision
    };
    let change = |revision: i64, changes: Value| PreferenceChange {
        scope: DOC_TRANSLATION_SCOPE.into(),
        expected_revision: revision,
        changes,
    };

    // Agents cannot rebind the translation account (person-only scope).
    assert!(person_only_scope(DOC_TRANSLATION_SCOPE));
    state.hub.create_local_session(
        "translation-agent".into(),
        "codex".into(),
        "/tmp".into(),
        "Agent".into(),
        SessionOrigin::Api,
        false,
    );
    let agent = state.hub.session_info("translation-agent").unwrap().meta;
    assert_eq!(
        update_value(
            &state,
            OWNER,
            "agent-write",
            &change(0, json!({"account_id": codex})),
            Some(&agent),
        )
        .await,
        Err("owner_only_preference")
    );

    // Only a Codex account the caller owns, and only an enrolled Machine.
    for (changes, code) in [
        (
            json!({"account_id": foreign}),
            "translation_account_invalid",
        ),
        (json!({"account_id": claude}), "translation_account_invalid"),
        (
            json!({"account_id": "55555555-5555-4555-8555-555555555555"}),
            "translation_account_invalid",
        ),
        (
            json!({"machine_id": "falcon"}),
            "translation_machine_invalid",
        ),
    ] {
        assert_eq!(
            update_value(
                &state,
                OWNER,
                &format!("refused-{changes}"),
                &change(0, changes.clone()),
                None
            )
            .await,
            Err(code),
            "{changes}"
        );
    }
    // A disabled Codex account and a revoked Machine are refused too.
    let disabled = account(&store, OWNER, "codex", "Disabled").await;
    let revision_now = store.provider_accounts(OWNER).await.unwrap().revision;
    let MutationResult::Applied(_) = store
        .mutate_provider_accounts(
            OWNER,
            "disable",
            &Mutation {
                expected_revision: revision_now,
                change: Change::SetEnabled {
                    id: disabled.parse().unwrap(),
                    enabled: false,
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("disable")
    };
    let enrollment = store
        .create_machine_enrollment("retired", "Retired", 60)
        .await
        .unwrap();
    let retired_key =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [31_u8; 32]);
    store
        .consume_machine_enrollment(
            &enrollment,
            &format!("ssh-ed25519 {retired_key}"),
            &retired_key,
        )
        .await
        .unwrap();
    store.revoke_machine("retired").await.unwrap();
    for (changes, code) in [
        (
            json!({"account_id": disabled}),
            "translation_account_invalid",
        ),
        (
            json!({"machine_id": "retired"}),
            "translation_machine_invalid",
        ),
    ] {
        assert_eq!(
            update_value(
                &state,
                OWNER,
                &format!("refused-{changes}"),
                &change(0, changes.clone()),
                None
            )
            .await,
            Err(code),
            "{changes}"
        );
    }
    let bind = change(0, json!({"account_id":codex,"machine_id":"ovh"}));
    assert_eq!(
        update_value(&state, OWNER, "bind", &bind, None).await,
        Err("step_up_required")
    );
    let approved = |op: &'static str, change: PreferenceChange| {
        let store = &store;
        async move {
            let crate::store::preferences::PreferenceResult::Applied(saved) = store
                .approved_preferences_for_test(OWNER, op, &change)
                .await
                .unwrap()
            else {
                panic!("approval failed")
            };
            saved
        }
    };
    let saved = approved("bind", bind).await;
    assert_eq!(saved.values["account_id"], codex);
    assert_eq!(saved.values["machine_id"], "ovh");
    // The idempotent receipt replays without revalidating.
    let replay = update_value(
        &state,
        OWNER,
        "bind",
        &change(0, json!({"account_id": codex, "machine_id": "ovh"})),
        None,
    )
    .await
    .unwrap();
    assert_eq!(replay["preferences"]["revision"], saved.revision);

    // A later removed account never blocks editing other fields.
    let stale = json!({"account_id": "66666666-6666-4666-8666-666666666666"});
    let current = revision().await;
    approved("stale", change(current, stale)).await;
    let edited = approved("enable", change(revision().await, json!({"enabled":true}))).await;
    assert_eq!(edited.values["enabled"], true);
    // Null restores the default account and automatic placement.
    let reset = approved(
        "reset",
        change(
            revision().await,
            json!({"account_id":null,"machine_id":null}),
        ),
    )
    .await;
    assert!(reset.values["account_id"].is_null());
    assert!(reset.values["machine_id"].is_null());
}

/// The owner's translation account never falls back: none set, another
/// owner's, a non-Codex or a disabled account degrades `account_unavailable`.
#[tokio::test]
async fn translation_account_resolution_never_falls_back() {
    use crate::server::provider_accounts::translation::{degraded, resolve};
    let data = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", data.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    user(&store, OWNER).await;
    user(&store, OTHER).await;
    let state = crate::session_task_stop_tests::app_state(store.clone(), data.path()).await;
    let accounts = &state.accounts;
    // No account chosen and no Codex default account.
    let refused = resolve(accounts, OWNER, None).await.err().unwrap();
    assert_eq!(refused.code, degraded::ACCOUNT_UNAVAILABLE);
    let codex = account(&store, OWNER, "codex", "OpenAI · Pika").await;
    let claude = account(&store, OWNER, "claude-code", "Personal").await;
    let foreign = account(&store, OTHER, "codex", "Not mine").await;
    let id = |raw: &str| {
        raw.parse::<crate::provider_account::ProviderAccountId>()
            .unwrap()
    };
    for refused in [
        resolve(accounts, OWNER, Some(&id(&foreign))).await,
        resolve(accounts, OWNER, Some(&id(&claude))).await,
    ] {
        assert_eq!(refused.err().unwrap().code, degraded::ACCOUNT_UNAVAILABLE);
    }
    let revision = store.provider_accounts(OWNER).await.unwrap().revision;
    let MutationResult::Applied(_) = store
        .mutate_provider_accounts(
            OWNER,
            "disable-codex",
            &Mutation {
                expected_revision: revision,
                change: Change::SetEnabled {
                    id: id(&codex),
                    enabled: false,
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("disable")
    };
    let disabled = resolve(accounts, OWNER, Some(&id(&codex)))
        .await
        .err()
        .unwrap();
    assert_eq!(disabled.code, degraded::ACCOUNT_UNAVAILABLE);
    // The refusal names the account it resolved.
    assert_eq!(disabled.label.as_deref(), Some("OpenAI · Pika"));
}
