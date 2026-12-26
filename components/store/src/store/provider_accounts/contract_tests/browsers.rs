//! Where the browser of an account lives, the shares, and what is still under way there.
use super::*;
use crate::store::provider_accounts::browser_pending_navigations::PendingNavigationRecord;
use crate::store::provider_accounts::browser_placements::Placement;
use crate::store::provider_accounts::browser_shares::{Member, share_key};

fn navigation(
    request: &str,
    owner: &str,
    key: &ProviderAccountId,
    at: i64,
) -> PendingNavigationRecord {
    PendingNavigationRecord {
        request_id: request.into(),
        owner_user_id: owner.into(),
        browser_key: key.clone(),
        machine_id: MACHINE.into(),
        instance_id: "b-1".into(),
        incarnation: 1,
        observed_at_ms: at,
        started_at_ms: at,
    }
}

impl Book<'_> {
    async fn open(
        &mut self,
        request: &str,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
        at: i64,
    ) {
        let admitted = self
            .store
            .admit_browser_placement(owner, account, machine, "b-1", at)
            .await;
        let admitted = admitted.map(|admitted| {
            admitted.map_err(crate::store::provider_accounts::browser_placements::Refusal::code)
        });
        self.note(&format!("{owner}: {request}"), admitted).await;
    }

    async fn retire(
        &mut self,
        request: &str,
        owner: &str,
        account: &ProviderAccountId,
        expected: u64,
    ) {
        let begun = self
            .store
            .begin_browser_retirement(owner, account, MACHINE, expected)
            .await;
        self.note(&format!("{owner}: {request}"), begun).await;
    }

    async fn placed(&mut self, owner: &str, account: &ProviderAccountId) {
        let store = self.store;
        self.note(
            &format!("{owner}: the placements"),
            store.browser_placements(owner, account).await,
        )
        .await;
        let mut machines = store.browser_placement_machines().await.unwrap();
        machines.sort();
        self.note("the Machines with a browser", Ok(machines)).await;
        let here = store.browser_placements_on_machine(MACHINE).await;
        self.note(
            "the browsers on a Machine",
            here.map(|all| {
                let mut owners: Vec<_> = all.into_iter().map(|(owner, _)| owner).collect();
                owners.sort();
                owners
            }),
        )
        .await;
    }

    async fn share_change(
        &mut self,
        owner: &str,
        operation: &str,
        change: Change,
    ) -> Option<Receipt> {
        let expected_revision = self.registry(owner).await.revision;
        let input = Mutation {
            expected_revision,
            change,
        };
        let result = self
            .store
            .mutate_browser_shares(owner, operation, &input)
            .await;
        self.mutated(operation, owner, operation, result).await
    }

    async fn share_reads(&mut self, owner: &str) {
        let store = self.store;
        let shares = store.browser_shares(owner).await.map(|all| {
            json!({"shares": all.shares, "members": all.members, "bindings": all.bindings,
                "unreadable": all.unreadable_bindings.len()})
        });
        self.note(&format!("{owner}: the shares"), shares).await;
        self.note(
            "shares that are being deleted",
            store.deleting_browser_shares().await,
        )
        .await;
        let resets = store.pending_share_resets().await;
        self.note("resets of shares under way", resets).await;
    }
}

#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn placements(book: &mut Book<'_>) {
    // Fiona
    const OWNER: &str = "66696f6e610000000000000000000000";
    let store = book.store;
    let account = book.owner(OWNER, "codex").await;
    book.open("open for nobody", "nobody", &account, MACHINE, 10)
        .await;
    book.open("open without a browser", OWNER, &account, MACHINE, 10)
        .await;
    book.change(
        OWNER,
        "browser",
        Change::SetBrowserEnabled {
            id: account.clone(),
            enabled: true,
        },
    )
    .await;
    book.open("open", OWNER, &account, MACHINE, 10).await;
    book.open("open again", OWNER, &account, MACHINE, 20).await;
    for machine in [MACHINE, OTHER_MACHINE] {
        let kept = store
            .record_browser_profile_revision(OWNER, &account, machine, 4)
            .await;
        book.note(&format!("the profile on {machine}"), kept).await;
    }
    book.placed(OWNER, &account).await;
    book.retire("retire an old profile", OWNER, &account, 3)
        .await;
    book.retire("retire", OWNER, &account, 4).await;
    book.open(
        "open while it is being retired",
        OWNER,
        &account,
        MACHINE,
        30,
    )
    .await;
    store
        .record_browser_profile_revision(OWNER, &account, MACHINE, 5)
        .await
        .unwrap();
    book.retire("retire again", OWNER, &account, 4).await;
    book.retire("retire with a profile to come", OWNER, &account, 9)
        .await;
    for (request, at) in [("first", 100), ("second", 200)] {
        let kept = store
            .record_browser_pending_navigation(&navigation(request, OWNER, &account, at))
            .await;
        book.note(&format!("a navigation, the {request}"), kept)
            .await;
    }
    book.note(
        "has it a navigation",
        store
            .has_pending_browser_navigation(OWNER, &account, 210)
            .await,
    )
    .await;
    book.note(
        "has it one much later",
        store
            .has_pending_browser_navigation(OWNER, &account, i64::MAX)
            .await,
    )
    .await;
    for machine in [None, Some(MACHINE), Some(OTHER_MACHINE)] {
        let all = store.pending_browser_navigations(machine).await;
        let all = all.map(|all| {
            all.into_iter()
                .map(|one| one.request_id)
                .collect::<Vec<_>>()
        });
        book.note(&format!("the navigations on {machine:?}"), all)
            .await;
    }
    book.note(
        "end the first",
        store.delete_browser_pending_navigation("first").await,
    )
    .await;
    book.note(
        "is it known",
        store.has_pending_browser_navigation_request("first").await,
    )
    .await;
    book.note(
        "end more",
        store
            .delete_browser_pending_navigations(&["first".into(), "third".into()])
            .await,
    )
    .await;
    book.note(
        "remove the placement",
        store
            .remove_browser_placement(OWNER, &account, MACHINE)
            .await,
    )
    .await;
    book.retire("retire nothing", OWNER, &account, 5).await;
    let elsewhere = Placement {
        account_id: account.clone(),
        machine_id: OTHER_MACHINE.into(),
        instance_id: "b-2".into(),
        profile_revision: 7,
        last_open_ms: 40,
    };
    book.note(
        "a placement from the inventory",
        store.upsert_browser_placement(OWNER, &elsewhere).await,
    )
    .await;
    book.placed(OWNER, &account).await;
}

#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn shares(book: &mut Book<'_>) {
    // Greta
    const OWNER: &str = "67726574610000000000000000000000";
    let store = book.store;
    let codex = book.owner(OWNER, "codex").await;
    let grok = book.create(OWNER, "grok", "grok").await;
    let second = book.create(OWNER, "second", "codex").await;
    book.change(
        OWNER,
        "browser",
        Change::SetBrowserEnabled {
            id: codex.clone(),
            enabled: true,
        },
    )
    .await;
    let member = |id: &ProviderAccountId| Member::account(id.clone());
    let wrong = Change::Rename {
        id: codex.clone(),
        label: "Work".into(),
    };
    book.share_change(OWNER, "not-a-share", wrong).await;
    let new = |label: &str| Change::CreateBrowserShare {
        label: label.into(),
    };
    book.share_change(OWNER, "no-label", new(" ")).await;
    let share = book
        .share_change(OWNER, "share", new(" Common "))
        .await
        .unwrap();
    let share = share.browser_share_id.unwrap();
    book.share_change(OWNER, "share", new(" Common ")).await;
    let join = |id: &ProviderAccountId, share: Option<&str>| Change::SetBrowserShare {
        member: member(id),
        share_id: share.map(str::to_owned),
    };
    book.share_change(OWNER, "join", join(&codex, Some(&share)))
        .await;
    book.share_change(
        OWNER,
        "join-of-the-same-family",
        join(&second, Some(&share)),
    )
    .await;
    book.share_change(OWNER, "join-of-another-family", join(&grok, Some(&share)))
        .await;
    let rename = Change::RenameBrowserShare {
        share_id: share.clone(),
        label: "Ours".into(),
    };
    book.share_change(OWNER, "rename", rename).await;
    book.share_change(OWNER, "leave", join(&codex, None)).await;
    book.share_change(OWNER, "join-of-a-bound-family", join(&second, Some(&share)))
        .await;
    book.share_reads(OWNER).await;

    let revision = store
        .browser_shares(OWNER)
        .await
        .unwrap()
        .share(&share)
        .unwrap()
        .revision;
    for (request, at, operation) in [
        ("reset an old membership", revision - 1, "reset"),
        ("reset", revision, "reset"),
        ("reset at the same time", revision, "other"),
    ] {
        let begun = store
            .begin_share_reset(OWNER, (&share, at), (MACHINE, 0), (operation, 1000))
            .await;
        book.note(request, begun).await;
    }
    book.share_change(OWNER, "leave-during-a-reset", join(&grok, None))
        .await;
    book.share_reads(OWNER).await;
    for operation in ["other", "reset", "reset"] {
        let done = store
            .finish_share_reset(OWNER, (&share, operation), true)
            .await;
        book.note(&format!("finish the reset {operation}"), done)
            .await;
    }
    book.share_change(OWNER, "join-after-the-reset", join(&codex, Some(&share)))
        .await;

    for (request, id, machine) in [
        ("open the share as one who is not in it", &second, MACHINE),
        ("open the share without a browser", &grok, MACHINE),
        ("open the share", &codex, MACHINE),
        ("open the share elsewhere", &codex, OTHER_MACHINE),
    ] {
        let member = member(id);
        let open = store
            .admit_shared_browser_placement(OWNER, (&member, &share), machine, "b-3", 50)
            .await;
        let open = open.map(|open| {
            open.map_err(crate::store::provider_accounts::browser_placements::Refusal::code)
        });
        book.note(request, open).await;
    }
    let key = share_key(OWNER, &share);
    store
        .record_browser_pending_navigation(&navigation("shared", OWNER, &key, 1000))
        .await
        .unwrap();
    let revision = store
        .browser_shares(OWNER)
        .await
        .unwrap()
        .share(&share)
        .unwrap()
        .revision;
    let begun = store
        .begin_share_reset(OWNER, (&share, revision), (MACHINE, 0), ("late", 1001))
        .await;
    book.note("reset during a navigation", begun).await;
    book.change(
        OWNER,
        "revoke-a-member",
        Change::BeginRevocation { id: grok.clone() },
    )
    .await;
    let gone = store
        .record_browser_share_revocation(OWNER, &share, MACHINE, || true)
        .await;
    book.note("revoke the profile of a share that stays", gone)
        .await;
    book.share_change(
        OWNER,
        "delete",
        Change::DeleteBrowserShare {
            share_id: share.clone(),
        },
    )
    .await;
    book.share_reads(OWNER).await;
    for (request, current) in [
        ("revoke its profile over an old connection", false),
        ("revoke its profile", true),
        ("revoke its profile again", true),
    ] {
        let gone = store
            .record_browser_share_revocation(OWNER, &share, MACHINE, || current)
            .await;
        book.note(request, gone).await;
    }
    let share = book
        .share_change(OWNER, "empty", new("Empty"))
        .await
        .unwrap()
        .browser_share_id
        .unwrap();
    book.share_change(
        OWNER,
        "delete-the-empty-one",
        Change::DeleteBrowserShare { share_id: share },
    )
    .await;
    book.share_reads(OWNER).await;
}
