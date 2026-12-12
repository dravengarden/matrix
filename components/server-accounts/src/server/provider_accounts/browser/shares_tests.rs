use super::super::{
    Authority, Resolved, authorize_account, authorize_shared, expected_identity, instance_id,
};
use super::*;
use crate::machine_protocol::machine_browser::{InstanceRef, StateEvent};
use crate::store::provider_accounts::Account;
use crate::store::provider_accounts::browser_shares::{Share, ShareMember, share_key};
use crate::store::provider_accounts::legacy_cards;

const OWNER: &str = "owner";

fn named(provider: &str, label: &str, browser_enabled: bool) -> Account {
    Account {
        id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
        provider_id: provider.into(),
        label: label.into(),
        enabled: true,
        revoking: false,
        identity_fingerprint: None,
        admission_revision: None,
        browser_enabled,
        portable_credentials: false,
    }
}

/// The adopted account of a former legacy card (Lynx, Pika, Fox, Mole): a
/// named account whose id is the card's browser key.
fn adopted(card: &str, browser_enabled: bool) -> Account {
    let provider = match card {
        "anthropic" => "claude-code",
        "openai" => "codex",
        "xai" => "grok",
        _ => "claude-deepseek",
    };
    Account {
        id: legacy_cards::browser_key(OWNER, card),
        ..named(provider, card, browser_enabled)
    }
}

/// The share member of [`adopted`]`(card)`.
fn card(card: &str) -> Member {
    Member::account(legacy_cards::browser_key(OWNER, card))
}

/// `accounts` and every adopted card account (browsers enabled).
fn with_cards(mut accounts: Vec<Account>) -> Vec<Account> {
    accounts.extend(legacy_cards::CARDS.iter().map(|card| adopted(card, true)));
    accounts
}

fn cards_registry() -> Registry {
    Registry {
        accounts: with_cards(Vec::new()),
        ..Registry::default()
    }
}

/// Lynx, Pika and Fox (the adopted anthropic, openai and xai cards) share
/// "Google"; Lark (a named Claude account) and Mole keep their own.
fn google(share_id: &str) -> Shares {
    let row = |family: &str| ShareMember {
        member: card(family),
        share_id: share_id.to_owned(),
        family: family.to_owned(),
    };
    Shares {
        shares: vec![Share {
            share_id: share_id.to_owned(),
            browser_key: share_key(OWNER, share_id),
            label: "Google".into(),
            created_ms: 1,
            revision: 4,
            deleting_ms: None,
            pending_reset: None,
        }],
        members: vec![row("anthropic"), row("openai"), row("xai")],
        bindings: Vec::new(),
        unreadable_bindings: Vec::new(),
    }
}

fn resolve_card(
    shares: &Shares,
    family: &str,
    registry: &Registry,
) -> Result<(ProviderAccountId, Option<ShareView>), &'static str> {
    resolve_key(
        Some(&card(family)),
        &legacy_cards::browser_key(OWNER, family),
        shares,
        |member| family_now(member, registry),
    )
}

#[test]
fn families_never_come_from_the_provider_catalog() {
    // Lark (claude-code) next to Lynx (the anthropic card): refused purely
    // by the static table, with no catalog involved.
    let lark = named("claude-code", "Lark", true);
    let registry = Registry {
        revision: 1,
        accounts: with_cards(vec![lark.clone()]),
        defaults: BTreeMap::new(),
    };
    assert_eq!(
        family_now(&Member::account(lark.id.clone()), &registry).as_deref(),
        Some("anthropic")
    );
    let mut mixed = google(&uuid::Uuid::new_v4().to_string());
    let share_id = mixed.shares[0].share_id.clone();
    mixed.members.push(ShareMember {
        member: Member::account(lark.id),
        share_id,
        family: "anthropic".into(),
    });
    assert_eq!(
        blocked(&mixed, "openai", &registry),
        Ok(Some("browser_share_family_conflict"))
    );
    // A Provider outside the table has no family at all.
    let stranger = named("future-provider", "?", true);
    let with_stranger = Registry {
        accounts: with_cards(vec![stranger.clone()]),
        ..registry
    };
    assert_eq!(
        family_now(&Member::account(stranger.id), &with_stranger),
        None
    );
}

#[test]
fn every_member_resolves_to_the_share_key_and_non_members_keep_theirs() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let shares = google(&share_id);
    let lark = named("claude-code", "Lark", true);
    let registry = Registry {
        revision: 1,
        accounts: with_cards(vec![lark.clone()]),
        defaults: BTreeMap::new(),
    };
    let key = share_key(OWNER, &share_id);
    for card in ["anthropic", "openai", "xai"] {
        let (resolved, view) = resolve_card(&shares, card, &registry).unwrap();
        assert_eq!(resolved, key, "{card}");
        let view = view.unwrap();
        assert_eq!(view.label, "Google");
        assert_eq!(view.members.len(), 3);
        // One instance per Machine for the whole share.
        assert_eq!(
            instance_id(OWNER, &resolved, "ovh"),
            instance_id(OWNER, &key, "ovh")
        );
    }
    // Mole and Lark are no members: their own keys, no share.
    let (mole, view) = resolve_card(&shares, "deepseek", &registry).unwrap();
    assert_eq!(mole, legacy_cards::browser_key(OWNER, "deepseek"));
    assert!(view.is_none());
    let (own, view) = resolve_key(
        Some(&Member::account(lark.id.clone())),
        &lark.id,
        &shares,
        |member| family_now(member, &registry),
    )
    .unwrap();
    assert_eq!((own, view), (lark.id.clone(), None));
    // A key known only from a retained placement has no member identity.
    let retained = legacy_cards::browser_key(OWNER, "gone");
    assert_eq!(
        resolve_key(None, &retained, &shares, |_| None).unwrap().0,
        retained
    );
    // The share key is none of the account or card keys.
    for other in [
        lark.id.clone(),
        legacy_cards::browser_key(OWNER, "anthropic"),
        legacy_cards::browser_key(OWNER, "openai"),
        legacy_cards::browser_key(OWNER, "xai"),
        legacy_cards::browser_key(OWNER, "deepseek"),
    ] {
        assert_ne!(key, other);
        assert_ne!(
            instance_id(OWNER, &key, "ovh"),
            instance_id(OWNER, &other, "ovh")
        );
    }
}

fn blocked(
    shares: &Shares,
    card: &str,
    registry: &Registry,
) -> Result<Option<&'static str>, &'static str> {
    resolve_card(shares, card, registry).map(|(_, view)| view.and_then(|view| view.blocked))
}

#[test]
fn resolution_blocks_a_share_that_would_mix_one_family() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let lark = named("claude-code", "Lark", true);
    let registry = Registry {
        revision: 1,
        accounts: with_cards(vec![lark.clone()]),
        defaults: BTreeMap::new(),
    };
    assert_eq!(blocked(&google(&share_id), "openai", &registry), Ok(None));
    // Should the store ever hold Lark next to Lynx, nobody shares.
    let mut mixed = google(&share_id);
    mixed.members.push(ShareMember {
        member: Member::account(lark.id.clone()),
        share_id: share_id.clone(),
        family: "anthropic".into(),
    });
    for card in ["anthropic", "openai"] {
        assert_eq!(
            blocked(&mixed, card, &registry),
            Ok(Some("browser_share_family_conflict"))
        );
    }
    // A member recorded under another family than the table gives it.
    let mut drifted = google(&share_id);
    drifted.members.push(ShareMember {
        member: Member::account(lark.id.clone()),
        share_id: share_id.clone(),
        family: "deepseek".into(),
    });
    assert_eq!(
        blocked(&drifted, "xai", &registry),
        Ok(Some("browser_share_family_drift"))
    );
    // A member whose family is no longer known.
    let mut unknown = google(&share_id);
    let stranger = named("mystery", "?", true);
    unknown.members.push(ShareMember {
        member: Member::account(stranger.id.clone()),
        share_id: share_id.clone(),
        family: "mystery".into(),
    });
    let with_stranger = Registry {
        accounts: with_cards(vec![stranger]),
        ..registry.clone()
    };
    assert_eq!(
        blocked(&unknown, "openai", &with_stranger),
        Ok(Some("browser_share_family_unknown"))
    );
    // A share being deleted is never resolved.
    let mut deleting = google(&share_id);
    deleting.shares[0].deleting_ms = Some(9);
    assert_eq!(
        resolve_card(&deleting, "openai", &cards_registry()).err(),
        Some("browser_share_changed")
    );
}

#[test]
fn a_bound_identitys_family_drift_blocks_every_member() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let lark = named("claude-code", "Lark", true);
    let registry = Registry {
        revision: 1,
        accounts: with_cards(vec![lark.clone()]),
        defaults: BTreeMap::new(),
    };
    // Lark left (or was revoked) after using the profile: still bound.
    let mut shares = google(&share_id);
    shares.members.retain(|row| row.member != card("anthropic"));
    shares.bindings.push(browser_shares::Binding {
        share_id: share_id.clone(),
        family: "anthropic".into(),
        member: Member::account(lark.id.clone()),
    });
    assert_eq!(blocked(&shares, "openai", &registry), Ok(None));
    // Should a reviewed table change ever remap Lark's family, its binding
    // (recorded under the old one) blocks the profile with Lark's cookies
    // for everybody until a confirmed reset.
    shares.bindings[0].family = "claude".into();
    let (key, view) = resolve_key(
        Some(&card("openai")),
        &legacy_cards::browser_key(OWNER, "openai"),
        &shares,
        |member| family_now(member, &registry),
    )
    .unwrap();
    let view = view.unwrap();
    assert_eq!(view.blocked, Some("browser_share_family_drift"));
    let pika = Resolved {
        owner: OWNER.into(),
        id: legacy_cards::browser_key(OWNER, "openai"),
        account: card_account("openai", true),
        key,
        share: Some(view),
    };
    let blocked_by = pika.share.as_ref().and_then(|share| share.blocked);
    assert_eq!(
        authorize_shared(Authority::Launch, &pika.account, blocked_by),
        Err("browser_share_family_drift")
    );
    // Resetting (the remedy) and stopping stay possible.
    assert_eq!(
        authorize_shared(Authority::Reset, &pika.account, blocked_by),
        Ok(())
    );
    assert_eq!(
        authorize_shared(Authority::Stop, &pika.account, blocked_by),
        Ok(())
    );
}

fn card_account(card: &str, enabled: bool) -> BrowserAccount {
    BrowserAccount::Named(adopted(card, enabled))
}

fn resolved(card: &str, enabled: bool, share_id: &str) -> Resolved {
    let shares = google(share_id);
    let (key, share) = resolve_card(&shares, card, &cards_registry()).unwrap();
    Resolved {
        owner: OWNER.into(),
        id: legacy_cards::browser_key(OWNER, card),
        account: card_account(card, enabled),
        key,
        share,
    }
}

#[test]
fn a_member_opens_the_share_only_with_its_own_browser_enabled() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let pika = resolved("openai", true, &share_id);
    let fox = resolved("xai", false, &share_id);
    assert_eq!(pika.key, fox.key);
    assert_eq!(
        authorize_account(Authority::Launch, true, &pika.account),
        Ok(())
    );
    // Fox's own browser is off: Fox cannot open or attach to the share,
    // although the share is open for Pika.
    assert_eq!(
        authorize_account(Authority::Launch, true, &fox.account),
        Err("browser_not_enabled")
    );
    assert_eq!(member_of(&pika.id, &pika.account), Some(card("openai")));
    // Resetting the share's profile also takes the member's own access;
    // stopping it stays possible.
    assert_eq!(
        authorize_shared(Authority::Reset, &pika.account, None),
        Ok(())
    );
    assert_eq!(
        authorize_shared(Authority::Reset, &fox.account, None),
        Err("browser_not_enabled")
    );
    assert_eq!(
        authorize_shared(Authority::Stop, &fox.account, None),
        Ok(())
    );
}

#[test]
fn a_member_sees_and_names_the_share_instance_as_its_own_card() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let pika = resolved("openai", true, &share_id);
    let event = StateEvent {
        policy_variant: None,
        request_id: None,
        instance: InstanceRef {
            account_id: pika.key.clone(),
            instance_id: instance_id(OWNER, &pika.key, "ovh"),
            incarnation: 3,
        },
        state: BrowserState::Detached,
        reason: None,
        geometry: None,
        scale: None,
        deadline_ms: None,
        attachment_id: None,
        snapshot_generation: None,
        snapshot_at_ms: None,
        profile_revision: Some(2),
        network: None,
        unsaved_state_lost: false,
        observed_at_ms: 1,
    };
    let shown = pika.present(&event);
    assert_eq!(shown.instance.account_id, pika.id);
    // The shown instance commands the share's instance on the Machine.
    assert_eq!(pika.inbound(&shown.instance).unwrap(), event.instance);
    // Another card's identity is never accepted for it.
    let fox = resolved("xai", true, &share_id);
    assert_eq!(
        pika.inbound(&fox.present(&event).instance),
        Err("invalid_argument")
    );
    let value = pika.state_json("ovh", &event);
    assert_eq!(value["share"]["label"], "Google");
    assert_eq!(value["share"]["members"].as_array().unwrap().len(), 3);
    assert_eq!(value["state"]["instance"]["account_id"], json!(pika.id));
}

#[test]
fn only_deleting_a_share_revokes_its_browser() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let key = share_key(OWNER, &share_id);
    let lark = named("claude-code", "Lark", true);
    let lynx = card("anthropic");
    let lynx_key = lynx.own_key(OWNER);
    let member_changes = [
        (
            Change::SetBrowserShare {
                member: lynx.clone(),
                share_id: None,
            },
            lynx_key.clone(),
        ),
        (
            Change::SetBrowserShare {
                member: lynx.clone(),
                share_id: Some(share_id.clone()),
            },
            lynx_key.clone(),
        ),
        (
            Change::SetBrowserEnabled {
                id: lark.id.clone(),
                enabled: false,
            },
            lark.id.clone(),
        ),
        (
            Change::SetEnabled {
                id: lark.id.clone(),
                enabled: false,
            },
            lark.id.clone(),
        ),
        (
            Change::BeginRevocation {
                id: lark.id.clone(),
            },
            lark.id.clone(),
        ),
    ];
    for (change, own) in member_changes {
        let effects = change_effects(OWNER, &change);
        assert!(!effects.is_empty(), "{change:?}");
        for effect in &effects {
            match effect {
                // Only the member's own browser and its own viewers.
                Effect::EndMemberViewers(member) | Effect::HibernateOwn(member, _) => {
                    assert_eq!(member, &own, "{change:?}");
                    assert_ne!(member, &key);
                }
                Effect::EndKeyViewers(_) | Effect::RevokeShare(_) => {
                    panic!("{change:?} touched the share: {effect:?}")
                }
            }
        }
    }
    // A named account joining never touches the share's running browser:
    // its network policy is the Machine's, not the membership's.
    let husky = named("antigravity", "Husky", true);
    assert_eq!(
        change_effects(
            OWNER,
            &Change::SetBrowserShare {
                member: Member::account(husky.id.clone()),
                share_id: Some(share_id.clone()),
            },
        ),
        vec![
            Effect::EndMemberViewers(husky.id.clone()),
            Effect::HibernateOwn(husky.id.clone(), "browser_share_changed"),
        ]
    );
    // Deleting the share revokes exactly the share's browser.
    assert_eq!(
        change_effects(
            OWNER,
            &Change::DeleteBrowserShare {
                share_id: share_id.clone()
            },
        ),
        vec![
            Effect::EndKeyViewers(key),
            Effect::RevokeShare(share_id.clone())
        ]
    );
    // Creating and renaming touch no browser.
    for change in [
        Change::CreateBrowserShare {
            label: "Google".into(),
        },
        Change::RenameBrowserShare {
            share_id: share_id.clone(),
            label: "G".into(),
        },
    ] {
        assert!(change_effects(OWNER, &change).is_empty());
    }
    // The Machine operation of a deletion is stable across retries.
    assert_eq!(
        machine_operation_id(OWNER, &share_id),
        machine_operation_id(OWNER, &share_id)
    );
    assert_ne!(
        machine_operation_id(OWNER, &share_id),
        machine_operation_id("other", &share_id)
    );
}

#[test]
fn a_reset_names_the_browser_identity_its_caller_observed() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let pika = resolved("openai", true, &share_id);
    assert_eq!(pika.identity(), format!("share:{share_id}:4"));
    // A membership change moves the identity: a reset captured before it
    // no longer matches and is refused.
    let mut moved = google(&share_id);
    moved.members.retain(|row| row.member != card("xai"));
    moved.shares[0].revision = 5;
    let (key, share) = resolve_card(&moved, "openai", &cards_registry()).unwrap();
    let after = Resolved {
        key,
        share,
        ..pika.clone()
    };
    assert_ne!(after.identity(), pika.identity());
    // Outside any share the identity is the card's own browser.
    let (own, none) = resolve_card(&moved, "deepseek", &cards_registry()).unwrap();
    let mole = Resolved {
        owner: OWNER.into(),
        id: own.clone(),
        account: card_account("deepseek", true),
        key: own,
        share: none,
    };
    assert_eq!(mole.identity(), "own");
    assert_eq!(
        pika.state_json("ovh", &event_of(&pika))["browser_identity"],
        json!(pika.identity())
    );
}

fn event_of(resolved: &Resolved) -> StateEvent {
    StateEvent {
        policy_variant: None,
        request_id: None,
        instance: InstanceRef {
            account_id: resolved.key.clone(),
            instance_id: "b-1".into(),
            incarnation: 1,
        },
        state: BrowserState::Hibernated,
        reason: None,
        geometry: None,
        scale: None,
        deadline_ms: None,
        attachment_id: None,
        snapshot_generation: None,
        snapshot_at_ms: None,
        profile_revision: Some(1),
        network: None,
        unsaved_state_lost: false,
        observed_at_ms: 1,
    }
}

#[test]
fn replayed_or_outdated_changes_touch_no_browser() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let lynx = card("anthropic");
    let join = Change::SetBrowserShare {
        member: lynx.clone(),
        share_id: Some(share_id.clone()),
    };
    assert!(!fresh_effects(OWNER, &join, false).is_empty());
    // A replay of the committed join never cancels or hibernates anything.
    assert!(fresh_effects(OWNER, &join, true).is_empty());
    // A deferred effect acts only while the change still holds.
    let shares = google(&share_id);
    assert!(change_holds_in(&join, &cards_registry(), &shares));
    let mut left = shares.clone();
    left.members.retain(|row| row.member != lynx);
    assert!(!change_holds_in(&join, &cards_registry(), &left));
    let lark = named("claude-code", "Lark", true);
    let registry = Registry {
        revision: 1,
        accounts: with_cards(vec![lark.clone()]),
        defaults: BTreeMap::new(),
    };
    let disable = Change::SetBrowserEnabled {
        id: lark.id.clone(),
        enabled: false,
    };
    // Re-enabled since: the old disable's hibernate does not run.
    assert!(!change_holds_in(&disable, &registry, &shares));
}

#[test]
fn pending_deletions_retry_with_backoff_until_confirmed() {
    let now = std::time::Instant::now();
    let mut retries = DeletionRetries::default();
    let key = (OWNER.to_owned(), uuid::Uuid::new_v4().to_string());
    let pending = vec![key.clone()];
    // New (or found after a restart): due at once.
    assert_eq!(retries.due(&pending, now), pending);
    retries.failed(&key, now);
    assert!(retries.due(&pending, now).is_empty());
    assert_eq!(
        retries.due(&pending, now + std::time::Duration::from_secs(5)),
        pending
    );
    // The delay doubles after each unconfirmed attempt, up to its bound.
    retries.failed(&key, now);
    assert!(
        retries
            .due(&pending, now + std::time::Duration::from_secs(9))
            .is_empty()
    );
    assert_eq!(
        retries.due(&pending, now + std::time::Duration::from_secs(10)),
        pending
    );
    for _ in 0..20 {
        retries.failed(&key, now);
    }
    assert_eq!(
        retries.due(&pending, now + std::time::Duration::from_secs(300)),
        pending
    );
    // A confirmed deletion is no longer pending and is forgotten.
    assert!(retries.due(&[], now).is_empty());
    assert!(retries.due.is_empty());
}

#[test]
fn a_pending_reset_is_left_to_its_own_request_first() {
    // The original request waits up to RESET_TIMEOUT; the reconciler
    // resends only after a grace beyond it.
    let timeout_ms = i64::try_from(super::super::RESET_TIMEOUT.as_millis()).unwrap();
    assert!(!reset_due(timeout_ms));
    assert!(reset_due(90_000));
}

#[test]
fn only_terminal_machine_answers_settle_a_share_reset() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let pika = resolved("openai", true, &share_id);
    let answer = |state, reason| StateEvent {
        state,
        reason,
        ..event_of(&pika)
    };
    // Carried out now, or the same operation already completed.
    assert_eq!(
        reset_outcome(&answer(
            BrowserState::Hibernated,
            Some(Reason::OwnerRequest)
        )),
        ResetOutcome::Applied
    );
    assert_eq!(
        reset_outcome(&answer(BrowserState::Hibernated, None)),
        ResetOutcome::Applied
    );
    // No fence was raised: this reset runs no further (it may have run
    // already, its completion since replaced by a later operation).
    assert_eq!(
        reset_outcome(&answer(BrowserState::Hibernated, Some(Reason::Superseded))),
        ResetOutcome::RunsNoFurther
    );
    // The Machine retained its fence (exit unconfirmed), another operation
    // holds it, or anything else: the Controller keeps its fence too.
    for reason in [
        Reason::Failed,
        Reason::Busy,
        Reason::Revoked,
        Reason::Unknown,
    ] {
        assert_eq!(
            reset_outcome(&answer(BrowserState::Hibernated, Some(reason))),
            ResetOutcome::Unsettled,
            "{reason:?}"
        );
    }
    for state in [
        BrowserState::Stopping,
        BrowserState::Detached,
        BrowserState::Starting,
    ] {
        assert_eq!(reset_outcome(&answer(state, None)), ResetOutcome::Unsettled);
    }
}

#[test]
fn a_lost_open_stops_only_the_members_own_running_browser() {
    use super::super::post_open_cleanup;
    for state in [
        BrowserState::Starting,
        BrowserState::Detached,
        BrowserState::Attached,
    ] {
        assert!(post_open_cleanup(false, state));
        // A share's browser serves its other members.
        assert!(!post_open_cleanup(true, state));
    }
    for state in [BrowserState::Hibernated, BrowserState::Stopping] {
        assert!(!post_open_cleanup(false, state));
    }
}

#[test]
fn an_identity_bound_open_refuses_another_browser_identity() {
    let share_id = uuid::Uuid::new_v4().to_string();
    let pika = resolved("openai", true, &share_id);
    // A plain open is not identity-bound.
    assert_eq!(expected_identity(None, &pika), Ok(()));
    assert_eq!(expected_identity(Some(&pika.identity()), &pika), Ok(()));
    // The card left the share (or it moved) since the restart was
    // confirmed: the reopen never opens the other profile.
    assert_eq!(
        expected_identity(Some("own"), &pika),
        Err("browser_identity_changed")
    );
    assert_eq!(
        expected_identity(Some(&format!("share:{share_id}:3")), &pika),
        Err("browser_identity_changed")
    );
}

#[tokio::test]
async fn a_replayed_or_stale_join_is_left_to_the_writer_before_any_machine_check() {
    let root = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let revision = store.provider_accounts(OWNER).await.unwrap().revision;
    // A fresh join at the current revision runs its own checks.
    assert_eq!(
        fresh_join(&store, OWNER, "join-1", revision).await,
        Ok(true)
    );
    // A stale revision is the writer's conflict, never a Machine refusal.
    assert_eq!(
        fresh_join(&store, OWNER, "join-1", revision + 1).await,
        Ok(false)
    );
    // A recorded operation is answered from its receipt.
    let created = store
        .mutate_browser_shares(
            OWNER,
            "create-1",
            &Mutation {
                expected_revision: revision,
                change: Change::CreateBrowserShare {
                    label: "Google".into(),
                },
            },
        )
        .await
        .unwrap();
    let MutationResult::Applied(receipt) = created else {
        panic!("{created:?}")
    };
    assert_eq!(
        fresh_join(&store, OWNER, "create-1", receipt.registry.revision).await,
        Ok(false)
    );
    assert_eq!(
        fresh_join(&store, OWNER, "join-2", receipt.registry.revision).await,
        Ok(true)
    );
}
