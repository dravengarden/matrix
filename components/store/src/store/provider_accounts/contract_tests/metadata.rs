//! Changes of the registry, the metadata of an account, and the identities behind them.
use super::*;
use crate::provider_account::NativeIdentity;
use crate::store::provider_accounts::agent_use::{
    AgentInitiatedUse, BackendMethod, CredentialKind, Custody,
};
use crate::store::provider_accounts::identities::{IdentityChange, Method};

pub(super) fn identity(subject: &str) -> NativeIdentity {
    NativeIdentity {
        authority: "fixture".into(),
        subject: subject.into(),
        tenant: None,
    }
}

fn sign_in_method(custody: Custody) -> BackendMethod {
    BackendMethod {
        id: "subscription".into(),
        kind: CredentialKind::Subscription,
        credential_schema: "signed-v1".into(),
        custody,
        requires_host_placement_pin: true,
        service_admission_required: false,
        network_constraints: vec![],
        identity_extractor: String::new(),
    }
}

fn method(provider: &str) -> Option<Method> {
    (provider == "codex").then(|| Method {
        kind: CredentialKind::Subscription,
        schema: "signed-v1".into(),
    })
}

#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn accounts(book: &mut Book<'_>) {
    // Anna
    const OWNER: &str = "616e6e61000000000000000000000000";
    let store = book.store;
    let create = |label: &str| Change::Create {
        provider_id: "codex".into(),
        label: label.into(),
    };
    let first = Mutation {
        expected_revision: 0,
        change: create(" Personal "),
    };
    book.mutate("an invalid operation ID", OWNER, "no good", &first)
        .await;
    let negative = Mutation {
        expected_revision: -1,
        change: create("Personal"),
    };
    book.mutate("a negative revision", OWNER, "create", &negative)
        .await;
    let bad = Mutation {
        expected_revision: 0,
        change: create("  "),
    };
    book.mutate("no label", OWNER, "create", &bad).await;
    book.note(
        "the registry of nobody",
        store.provider_accounts("nobody").await,
    )
    .await;
    let one = book
        .mutate("create", OWNER, "create", &first)
        .await
        .unwrap()
        .account_id;
    book.mutate("create again", OWNER, "create", &first).await;
    book.mutate("another request with the same ID", OWNER, "create", &bad)
        .await;
    book.mutate("an old revision", OWNER, "second", &first)
        .await;
    let two = book.create(OWNER, "second", "codex").await;
    let unknown: ProviderAccountId = uuid::Uuid::from_u128(7).to_string().try_into().unwrap();

    let rename = |id: &ProviderAccountId, label: &str| Change::Rename {
        id: id.clone(),
        label: label.into(),
    };
    book.change(OWNER, "rename", rename(&one, " Work ")).await;
    book.change(OWNER, "rename-unknown", rename(&unknown, "Work"))
        .await;
    book.change(OWNER, "rename-badly", rename(&one, "\n")).await;
    let default = |id: &ProviderAccountId, provider: &str| Change::SetDefault {
        provider_id: provider.into(),
        id: id.clone(),
    };
    book.change(OWNER, "default", default(&one, "codex")).await;
    book.change(OWNER, "default-of-another", default(&one, "grok"))
        .await;
    book.change(OWNER, "default-of-none", default(&one, "No Provider"))
        .await;
    book.change(
        OWNER,
        "service-default",
        default(&ProviderAccountId::default(), "grok"),
    )
    .await;
    let enabled = |id: &ProviderAccountId, enabled| Change::SetEnabled {
        id: id.clone(),
        enabled,
    };
    book.change(OWNER, "disable-the-default", enabled(&one, false))
        .await;
    book.change(OWNER, "disable", enabled(&two, false)).await;
    let browser = |id: &ProviderAccountId, enabled| Change::SetBrowserEnabled {
        id: id.clone(),
        enabled,
    };
    book.change(OWNER, "browser-of-a-disabled-one", browser(&two, true))
        .await;
    book.change(OWNER, "browser", browser(&one, true)).await;
    book.change(OWNER, "enable", enabled(&two, true)).await;
    book.change(OWNER, "enable-again", enabled(&two, true))
        .await;
    let bind = |id: &ProviderAccountId, subject: &str| Change::BindIdentity {
        id: id.clone(),
        provider_id: "codex".into(),
        identity: identity(subject),
    };
    book.change(OWNER, "bind", bind(&one, "one")).await;
    book.change(OWNER, "bind-again", bind(&one, "one")).await;
    book.change(OWNER, "bind-another", bind(&one, "two")).await;
    book.change(OWNER, "bind-one-in-use", bind(&two, "one"))
        .await;

    let using = |id: &ProviderAccountId, value| Change::SetAgentInitiatedUse {
        id: id.clone(),
        value,
    };
    book.change(
        OWNER,
        "use-without-metadata",
        using(&one, AgentInitiatedUse::Deny),
    )
    .await;
    let portable = sign_in_method(Custody::Portable);
    for (request, owner, id, provider, vendor) in [
        ("metadata without a vendor", OWNER, &one, "codex", ""),
        (
            "metadata of an unknown account",
            OWNER,
            &unknown,
            "codex",
            "openai",
        ),
        ("metadata for another Provider", OWNER, &one, "grok", "xai"),
        (
            "metadata of an owner without a registry",
            "nobody",
            &one,
            "codex",
            "openai",
        ),
        ("metadata", OWNER, &one, "codex", "openai"),
        ("metadata of the second", OWNER, &two, "codex", "openai"),
    ] {
        let done = store
            .backfill_account_metadata(owner, id, provider, &portable, vendor)
            .await;
        book.note(request, done).await;
    }
    book.change(OWNER, "bind-the-second", bind(&two, "two"))
        .await;
    let native = sign_in_method(Custody::MachineNative);
    let done = store
        .backfill_account_metadata(OWNER, &two, "codex", &native, "openai")
        .await;
    book.note("metadata after an identity and a move to the Machine", done)
        .await;
    book.change(OWNER, "use", using(&one, AgentInitiatedUse::Deny))
        .await;
    for (request, owner, id) in [
        ("read the metadata", OWNER, one.as_str()),
        ("read the metadata of nobody", "nobody", one.as_str()),
        ("read unknown metadata", OWNER, unknown.as_str()),
    ] {
        let read = store.account_metadata(owner, id).await;
        let read = read.map(|found| found.map(|row| format!("{row:?}")));
        // The row has the whole registry with it, which the changes show.
        let read =
            read.map(|row| row.map(|row| row.split(", registry").next().unwrap().to_owned()));
        book.note(request, read).await;
    }
    for (request, account) in [
        ("the owner of an account", &one),
        ("the owner of none", &unknown),
    ] {
        book.note(request, store.provider_account_owner(account).await)
            .await;
    }
    let operation = store
        .provider_account_operation(OWNER, "rename")
        .await
        .unwrap()
        .unwrap();
    book.note("the hash of an operation", Ok(operation.0)).await;
    let none = store.provider_account_operation(OWNER, "unknown").await;
    book.note("an unknown operation", none.map(|found| found.is_none()))
        .await;
    let count = store.card_account_count(OWNER).await;
    book.note("the number of accounts", count.map(|count| json!(count)))
        .await;
}

#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn identities(book: &mut Book<'_>) {
    // Bella
    const OWNER: &str = "62656c6c610000000000000000000000";
    let store = book.store;
    let one = book.owner(OWNER, "codex").await;
    let two = book.create(OWNER, "second", "codex").await;
    let bare = book.create(OWNER, "third", "codex").await;
    for (account, subject) in [(&one, "one"), (&two, "two")] {
        let change = Change::BindIdentity {
            id: account.clone(),
            provider_id: "codex".into(),
            identity: identity(subject),
        };
        book.change(OWNER, &format!("bind-{subject}"), change).await;
        let native = sign_in_method(Custody::MachineNative);
        let done = store
            .backfill_account_metadata(OWNER, account, "codex", &native, "openai")
            .await;
        book.note(&format!("metadata of {subject}"), done).await;
    }
    let registry = book.registry(OWNER).await;
    let groups = store
        .account_groups(OWNER, &registry, method)
        .await
        .unwrap();
    book.note("no groups yet", Ok(groups.len())).await;
    // The order of the accounts is that of their IDs, so one after the other.
    let report = store.backfill_account_groups(OWNER, method).await.unwrap();
    book.groups(OWNER, &[&one, &two, &bare], method).await;
    book.note("groups for the accounts", Ok(format!("{report:?}")))
        .await;
    let report = store.backfill_account_groups(OWNER, method).await;
    book.note("groups again", report.map(|report| format!("{report:?}")))
        .await;
    let mut old = registry.clone();
    old.revision -= 1;
    let groups = store.account_groups(OWNER, &old, method).await;
    book.note(
        "groups for an old registry",
        groups.map(|groups| groups.len()),
    )
    .await;

    let groups = store
        .account_groups(OWNER, &registry, method)
        .await
        .unwrap();
    let [member, primary] = [&one, &two].map(|id| groups[id.as_str()].identity_id.clone());
    let link = |operation: &str, revisions: (i64, i64), unlink, confirmed| IdentityChange {
        operation_id: operation.into(),
        member: member.clone(),
        primary: primary.clone(),
        member_revision: revisions.0,
        primary_revision: revisions.1,
        registry_revision: registry.revision,
        unlink,
        confirmed,
    };
    for (request, change, person) in [
        (
            "link without a person",
            link("link", (1, 1), false, true),
            false,
        ),
        (
            "link without a confirmation",
            link("link", (1, 1), false, false),
            true,
        ),
        (
            "link an old identity",
            link("link", (2, 1), false, true),
            true,
        ),
        (
            "take off what is not linked",
            link("link", (1, 1), true, true),
            true,
        ),
        ("link", link("link", (1, 1), false, true), true),
        ("link again", link("link", (1, 1), false, true), true),
        (
            "another request with that ID",
            link("link", (1, 1), true, true),
            true,
        ),
        ("take it off", link("unlink", (2, 2), true, true), true),
        ("link once more", link("relink", (3, 3), false, true), true),
    ] {
        let done = store
            .change_identity(OWNER, &change, || person, method)
            .await;
        book.note(request, done).await;
    }
    book.groups(OWNER, &[&one, &two, &bare], method).await;
    let id = one.as_str();
    for (request, meter, at, key) in [
        ("a pool without a meter", "unknown", 5, "openai:a"),
        ("a pool", "weekly", 5, "openai:a"),
        ("the same pool again", "weekly", 5, "openai:a"),
        ("another pool at that time", "weekly", 5, "openai:b"),
        ("another pool later", "weekly", 6, "openai:b"),
    ] {
        book.note(
            request,
            store.record_verified_pool(OWNER, id, meter, at, key).await,
        )
        .await;
    }
    let bare = bare.as_str();
    let refused = store
        .record_verified_pool(OWNER, bare, "weekly", 5, "openai:a")
        .await;
    book.note("a pool of an account without an entitlement", refused)
        .await;
    for at in [5, 7] {
        book.note(
            &format!("the pools at {at}"),
            store.verified_pools(OWNER, id, at).await,
        )
        .await;
    }
    book.change(OWNER, "revoke", Change::BeginRevocation { id: one.clone() })
        .await;
    book.groups(OWNER, &[&one, &two], method).await;
}

impl Book<'_> {
    /// The groups of these accounts, each by itself: the order of the map is that of the IDs.
    async fn groups(
        &mut self,
        owner: &str,
        accounts: &[&ProviderAccountId],
        method: impl Fn(&str) -> Option<Method>,
    ) {
        let registry = self.registry(owner).await;
        let groups = self
            .store
            .account_groups(owner, &registry, method)
            .await
            .unwrap();
        for account in accounts {
            let group = groups.get(account.as_str());
            self.note(&format!("{owner}: the group of an account"), Ok(group))
                .await;
        }
    }
}
