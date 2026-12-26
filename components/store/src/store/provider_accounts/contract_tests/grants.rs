//! The journal of grants: prepared, committed for one Machine, or cancelled.
use super::metadata::identity;
use super::*;
use crate::store::provider_accounts::grants::{Outcome, Prepare, Receipt as Grant};

pub(super) fn noted(outcome: Result<Outcome>) -> Result<Value> {
    outcome.map(|outcome| match outcome {
        Outcome::Applied(receipt) => json!({"applied": receipt}),
        Outcome::Rejected(code) => json!({"rejected": code}),
    })
}

pub(super) fn prepare(account: &ProviderAccountId, revision: i64) -> Prepare {
    Prepare {
        expected_revision: revision,
        account_id: account.clone(),
        provider_id: "codex".into(),
        machine_id: MACHINE.into(),
        recipient_fingerprint: recipient(3),
        candidate_fingerprint: "b".repeat(64),
        expected_generation: 0,
        identity: identity("person"),
    }
}

impl Book<'_> {
    pub(super) async fn prepare(
        &mut self,
        request: &str,
        owner: &str,
        operation: &str,
        input: &Prepare,
    ) -> Option<Grant> {
        let outcome = self
            .store
            .prepare_provider_grant(owner, operation, input)
            .await;
        let receipt = match &outcome {
            Ok(Outcome::Applied(receipt)) => Some(receipt.clone()),
            _ => None,
        };
        self.note(&format!("{owner}: {request}"), noted(outcome))
            .await;
        receipt
    }

    async fn admit(&mut self, owner: &str, operation: &str, machine: &str) {
        let admitted =
            self.store
                .with_provider_grant_admission(owner, operation, machine, |admission| {
                    Ok(admission.receipt().phase.clone())
                });
        let admitted = admitted.await;
        self.note(
            &format!("{owner}: admit {operation} on {machine}"),
            admitted,
        )
        .await;
    }
}

#[allow(clippy::too_many_lines)] // One recorded story, whose requests stay in order.
pub(super) async fn journal(book: &mut Book<'_>) {
    // Emma
    const OWNER: &str = "656d6d61000000000000000000000000";
    let store = book.store;
    let account = book.owner(OWNER, "codex").await;
    let input = prepare(&account, 1);
    let with = |edit: fn(&mut Prepare)| {
        let mut other = input.clone();
        edit(&mut other);
        other
    };
    book.prepare(
        "prepare without a hash",
        OWNER,
        "grant",
        &with(|p| p.candidate_fingerprint = "no".into()),
    )
    .await;
    book.prepare("prepare for nobody", "nobody", "grant", &input)
        .await;
    book.prepare(
        "prepare for an unknown Machine",
        OWNER,
        "grant",
        &with(|p| p.machine_id = "unknown".into()),
    )
    .await;
    book.prepare(
        "prepare for an old enrolment",
        OWNER,
        "grant",
        &with(|p| p.machine_id = OTHER_MACHINE.into()),
    )
    .await;
    book.prepare(
        "prepare at an old revision",
        OWNER,
        "grant",
        &with(|p| p.expected_revision = 0),
    )
    .await;
    book.prepare(
        "prepare for another Provider",
        OWNER,
        "grant",
        &with(|p| p.provider_id = "grok".into()),
    )
    .await;
    let grant = book
        .prepare("prepare", OWNER, "grant", &input)
        .await
        .unwrap();
    book.prepare("prepare again", OWNER, "grant", &input).await;
    book.prepare(
        "another request with that ID",
        OWNER,
        "grant",
        &with(|p| p.expected_generation = 3),
    )
    .await;
    book.admit(OWNER, "grant", MACHINE).await;
    let mut wrong = grant.clone();
    wrong.candidate_fingerprint = "c".repeat(64);
    for (request, intent, generation) in [
        ("finish another candidate", &wrong, 1),
        ("finish with another generation", &grant, 2),
        ("finish", &grant, 1),
        ("finish again", &grant, 1),
    ] {
        let done = store.finish_provider_grant(OWNER, intent, generation).await;
        book.note(request, noted(done)).await;
    }
    book.note(
        "cancel what is finished",
        noted(store.cancel_provider_grant(OWNER, &grant).await),
    )
    .await;
    book.note(
        "cancel for another owner",
        noted(store.cancel_provider_grant("nobody", &grant).await),
    )
    .await;
    book.admit(OWNER, "grant", MACHINE).await;
    book.admit(OWNER, "grant", OTHER_MACHINE).await;
    book.admit("nobody", "grant", MACHINE).await;
    let commitment = grant.commitment().unwrap();
    book.note(
        "the route of a grant",
        store.provider_grant_route(&commitment).await,
    )
    .await;
    book.note("no route", store.provider_grant_route("unknown").await)
        .await;
    book.note(
        "the receipt of a grant",
        store.provider_grant_receipt(OWNER, "grant").await,
    )
    .await;
    book.note(
        "no receipt of a grant",
        store.provider_grant_receipt("nobody", "grant").await,
    )
    .await;

    let second = book
        .prepare(
            "prepare a second one",
            OWNER,
            "second",
            &prepare(&account, 2),
        )
        .await;
    let second = second.unwrap();
    book.note(
        "cancel",
        noted(store.cancel_provider_grant(OWNER, &second).await),
    )
    .await;
    book.note(
        "cancel again",
        noted(store.cancel_provider_grant(OWNER, &second).await),
    )
    .await;
    let revision = book.registry(OWNER).await.revision;
    let third = book
        .prepare(
            "prepare a third one",
            OWNER,
            "third",
            &prepare(&account, revision),
        )
        .await;
    let third = third.unwrap();
    // A change of the registry in between ends the attempt.
    book.change(
        OWNER,
        "rename",
        Change::Rename {
            id: account.clone(),
            label: "Work".into(),
        },
    )
    .await;
    let late = store.finish_provider_grant(OWNER, &third, 1).await;
    book.note("finish after a change of the registry", noted(late))
        .await;
    book.admit(OWNER, "grant", MACHINE).await;
}
