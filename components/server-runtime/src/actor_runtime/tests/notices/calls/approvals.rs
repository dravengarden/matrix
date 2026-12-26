//! The same calls about approvals to a Store that has them, and to one whose rows have
//! moved to `approvals:<parent>`.
use super::{super::located::located, *};
use crate::store::{
    ApprovalDecision, ApprovalDecisionInput, ApprovalNoticeInput, ApprovalNoticeOutcome,
    ApprovalScopeKind, DeferredSettlement, NewApproval, approval_notice_completion_id,
    managed_calls::WITHDRAWN,
};

pub(super) async fn say(
    host: &Host,
    op: &str,
    parent: &str,
    command: steps::Command,
) -> Result<steps::Reply> {
    let actor = format!("approvals:{parent}");
    let turn = Turn {
        component: Some("approvals"),
        input: json!(command),
        ..request(host.ledger().epoch(), &actor, op, 0)
    };
    let reply = host.turn_reply(&turn, None).await?.reply;
    Ok(serde_json::from_value(reply.context("no reply")?)?)
}

/// Those that were asked so far, with their parent and request.
type Known = Vec<(String, String, usize)>;

fn ask(rng: &mut StdRng, step: usize, parent: &str, now: i64) -> NewApproval {
    let scope = [ApprovalScopeKind::Policy, ApprovalScopeKind::Preset][rng.gen_range(0..2)];
    NewApproval {
        approval_id: format!("apr-{step}"),
        parent_session_id: parent.into(),
        request_id: format!("r{}", rng.gen_range(0..4)),
        scope_kind: scope,
        scope_value: "strong".into(),
        request_fingerprint: ["f", "f", "f", "other"][rng.gen_range(0..4)].into(),
        agent: "codex".into(),
        purpose_json: "{}".into(),
        summary: "look".into(),
        reason: "hard".into(),
        preset: None,
        deferred_call_json: rng.gen_bool(0.6).then(|| "{}".into()),
        expires_at_ms: now + rng.gen_range(5..80),
        now_ms: now,
    }
}

fn notice(step: usize) -> ApprovalNoticeInput {
    ApprovalNoticeInput {
        notice_text: format!("no {step}"),
        clear_generation: 0,
    }
}

/// One thing that the host does, and what the Store answers.
async fn does(store: &Store, rng: &mut StdRng, step: usize, known: &Known) -> Result<String> {
    let now = 1_000 + 3 * i64::try_from(step)?;
    let parent = ["a", "a", "a", "b", "gone"][rng.gen_range(0..5)];
    let kind = rng.gen_range(0..16);
    if kind < 4 || known.is_empty() {
        let new = ask(rng, step, parent, now);
        return Ok(format!(
            "ask {:?}",
            store.record_pending_approval(&new).await?
        ));
    }
    let newest = known.len().min(6);
    let (id, own, request) = &known[known.len() - rng.gen_range(1..=newest)];
    // Mostly its own parent.
    let parent = if rng.gen_bool(0.9) { own } else { parent };
    Ok(match kind {
        4..=6 => {
            let decision = [
                ApprovalDecision::Once,
                ApprovalDecision::Session,
                ApprovalDecision::Decline,
            ][rng.gen_range(0..3)];
            let forgotten = rng.gen_bool(0.1);
            let decide = |id: &str| ApprovalDecisionInput {
                approval_id: id.into(),
                decision,
                decline_notice: (!forgotten).then(|| notice(step)),
            };
            let mut decisions = vec![decide(id)];
            if rng.gen_bool(0.4) {
                decisions.push(decide(&known[known.len() - 1].0));
            }
            let ttl = rng.gen_range(10..60);
            let decided = store.decide_approval_batch(parent, &decisions, ttl, now);
            // A refused batch changes nothing.
            match decided.await {
                Ok(decided) => format!("decide {decided:?}"),
                Err(error) => format!("refused {error}"),
            }
        }
        7 => format!("seen {}", store.mark_approval_seen(parent, id, now).await?),
        8 => {
            let admitted = store.mark_approval_admitted(parent, id, "f", now);
            format!("admitted {}", admitted.await?)
        }
        9 => {
            let applied = store.mark_approval_policy_applied(parent, id, now);
            format!("applied {}", applied.await?)
        }
        10 => {
            let request = if rng.gen_bool(0.8) { *request } else { 0 };
            let call = format!("{own}-call-{request}");
            let sent = store.settle_deferred_approval_dispatched(parent, id, "f", &call, now);
            format!("dispatched {}", sent.await?)
        }
        11 => {
            let notice = notice(step);
            let failed = store.settle_deferred_approval_failed(parent, id, &notice, now);
            format!("failed {:?}", failed.await?)
        }
        12 if rng.gen_bool(0.5) => {
            let gone = store.discard_deferred_approval(parent, id, now);
            format!("discarded {}", gone.await?)
        }
        12 => {
            let before = now - rng.gen_range(0..200);
            let pruned = store.prune_terminal_approvals(before).await?;
            format!("pruned {}", pruned.min(1))
        }
        13 => {
            let notice = notice(step);
            let taken = store.withdraw_deferred_approval(parent, id, &notice, now);
            format!("withdrawn {:?}", taken.await?)
        }
        14 if rng.gen_bool(0.3) => {
            let mut all = store.withdraw_approvals_of_deleted(parent, now).await?;
            all.sort();
            format!("all withdrawn {}", all.join(","))
        }
        _ => format!("expired {:?}", store.expire_approvals(now).await?),
    })
}

/// Where the notices are actors, only the session keeps the text of one, and a settled
/// one stays when its approval is pruned. Nobody can ask for it then.
async fn shown(store: &Store, known: &Known, now: i64) -> Result<Vec<String>> {
    let mut all = Vec::new();
    for parent in ["a", "b", "gone"] {
        all.push(format!("{}", store.approval_prompt_revision(parent).await?));
        all.push(format!("open {}", store.has_open_approval(parent).await?));
    }
    for (id, parent, _) in known {
        let approval = store.managed_call_approval(parent, id).await?;
        all.push(format!("{approval:?}"));
        if approval.is_none() {
            continue;
        }
        for outcome in [
            ApprovalNoticeOutcome::Declined,
            ApprovalNoticeOutcome::Failed,
        ] {
            let notice = approval_notice_completion_id(id, outcome);
            let notice = store.approval_notice(parent, &notice).await?;
            let shown = notice.map(|one| (one.ledger.state, one.outcome));
            all.push(format!("{shown:?}"));
        }
    }
    let open = store.load_recoverable_approvals(now).await?;
    all.extend(open.iter().map(|one| one.approval_id.clone()));
    Ok(all)
}

/// Any order of questions and answers, before and after the move. Nothing is launched.
#[tokio::test]
async fn moved_approvals_answer_as_they_did() -> Result<()> {
    let (mut kinds, mut texts) = (BTreeSet::new(), 0);
    for seed in 0..16 {
        let (old, new, home) = (tempdir()?, tempdir()?, tempdir()?);
        let main = main_store(old.path()).await?;
        let mut other = main_store(new.path()).await?;
        for store in [&main, &other] {
            for (parent, n) in PARENTS
                .iter()
                .flat_map(|parent| (0..3).map(move |n| (parent, n)))
            {
                let call = format!("{parent}-call-{n}");
                let (child, asks) = (format!("{parent}-child-{n}"), format!("r{n}"));
                let call = managed_call([*parent, &call, &child, &asks], "look", true, 10);
                store.admit_managed_call(&call.0, &call.1).await?;
            }
        }
        let host = Arc::new(calls_home(home.path()).await?);
        let mut known = Known::new();
        for step in 0..200 {
            if step == 40 {
                // Some notices were settled before the move.
                let settled = "UPDATE approval_notices SET state='consumed' WHERE rowid % 2 = 0";
                for store in [&main, &other] {
                    store.execute_for_test(settled).await?;
                }
                super::super::moved::import(&other, &host, home.path()).await?;
                drop(other);
                other = located(new.path(), home.path(), &host).await?;
            }
            if step == 120 {
                for store in [&main, &other] {
                    let trashed = "UPDATE sessions SET trashed_at_ms=5 WHERE id='b'";
                    store.execute_for_test(trashed).await?;
                }
            }
            let mut answers = Vec::new();
            for store in [&main, &other] {
                let mut rng = StdRng::seed_from_u64(seed * 1_000 + step as u64);
                answers.push(does(store, &mut rng, step, &known).await?);
            }
            let case = format!("seed {seed} step {step}");
            assert_eq!(answers[1], answers[0], "{case}");
            let words: Vec<_> = answers[0].split([' ', '{', '(']).take(2).collect();
            kinds.insert(words.join(" "));
            for parent in PARENTS {
                let id = format!("apr-{step}");
                if let Some(one) = main.managed_call_approval(parent, &id).await? {
                    known.push((id, parent.into(), one.request_id[1..].parse()?));
                }
            }
            settle(&host).await?;
            let now = 1_000 + 3 * step as i64;
            let (shown, today) = (shown(&other, &known, now), shown(&main, &known, now));
            assert_eq!(shown.await?, today.await?, "{case} {}", answers[0]);
        }
        for parent in PARENTS {
            for (id, text) in session(&host, &format!("session:{parent}")).told {
                // Its approval may be pruned.
                let Some(today) = main.approval_notice(parent, &id).await? else {
                    continue;
                };
                assert_eq!(today.ledger.notice_text, text, "{id}");
                texts += 1;
            }
        }
        assert_eq!(host.scalar("SELECT count(*) FROM effects"), 0);
        assert!(host.parked_deliveries(10)?.is_empty());
        host.shutdown().await?;
    }
    assert!(texts > 0);
    for kind in [
        "ask Recorded",
        "ask Existing",
        "ask Conflict",
        "ask ParentUnavailable",
        "decide Decided",
        "decide ParentUnavailable",
        "refused declining",
        "seen true",
        "admitted true",
        "applied true",
        "dispatched true",
        "failed Settled",
        "failed NotPending",
        "failed ParentUnavailable",
        "discarded true",
        "withdrawn Settled",
        "withdrawn NotPending",
        "withdrawn ParentUnavailable",
        "all withdrawn",
        "pruned 1",
        "expired [\"a\"]",
    ] {
        assert!(kinds.contains(kind), "{kind}: {kinds:?}");
    }
    Ok(())
}

/// A person was asked for this call of `a`, and allowed it.
async fn allowed(store: &Store, id: &str) -> Result<()> {
    let new = NewApproval {
        approval_id: format!("apr-{id}"),
        parent_session_id: "a".into(),
        request_id: format!("r-{id}"),
        scope_kind: ApprovalScopeKind::Preset,
        scope_value: "strong".into(),
        request_fingerprint: "f".into(),
        agent: "codex".into(),
        purpose_json: "{}".into(),
        summary: "look".into(),
        reason: "hard".into(),
        preset: None,
        deferred_call_json: Some("{}".into()),
        expires_at_ms: 60_000,
        now_ms: 1_000,
    };
    store.record_pending_approval(&new).await?;
    let yes = ApprovalDecisionInput {
        approval_id: new.approval_id,
        decision: ApprovalDecision::Once,
        decline_notice: None,
    };
    store
        .decide_approval_batch(
            "a",
            &[yes],
            chrono::Utc::now().timestamp_millis() + 60_000,
            1_001,
        )
        .await?;
    Ok(())
}

/// The call `id` for the request `asked`, allowed by the approval of `by`.
fn launched(id: &str, asked: &str, by: &str) -> Call {
    let ids = ["a", id, &format!("child-{id}"), &format!("r-{asked}")];
    let (record, request) = managed_call(ids, "look", true, 1_002);
    Call::Admit(Box::new(Admit {
        record,
        request,
        owner_turn: None,
        owner: None,
        clear_generation: 0,
        approval: Some(format!("apr-{by}")),
        approval_until_ms: None,
    }))
}

/// In the ledger too a launch and its withdrawal exclude each other, in any order and
/// after a restart, and the agent hears once of what was taken back.
#[tokio::test]
async fn a_launch_in_the_ledger_and_its_withdrawal_exclude_each_other() -> Result<()> {
    let (main, home) = (tempdir()?, tempdir()?);
    let store = main_store(main.path()).await?;
    let host = Arc::new(calls_home(home.path()).await?);
    super::super::moved::import(&store, &host, home.path()).await?;
    drop(store);
    let store = located(main.path(), home.path(), &host).await?;
    let taken = async |id: &str| {
        let approval = format!("apr-{id}");
        let notice = notice(0);
        let taken = store.withdraw_deferred_approval("a", &approval, &notice, 1_003);
        taken.await
    };
    let (yes, no) = (DeferredSettlement::Settled, DeferredSettlement::NotPending);

    // It is for one request only.
    for id in ["early", "late", "deleted", "other"] {
        allowed(&store, id).await?;
    }
    let wrong = launched("c-other", "other", "late");
    assert!(super::say(&host, "wrong", "c-other", &wrong).await.is_err());
    assert_eq!(taken("other").await?, yes);

    // Taken back first, then the launch, also with the approval of a deleted parent.
    assert_eq!(taken("early").await?, yes);
    assert_eq!(taken("early").await?, no);
    // The preset is still live, but the policy decision expired during preflight.
    let mut expired = launched("c-expired", "late", "late");
    let Call::Admit(new) = &mut expired else {
        unreachable!()
    };
    new.approval_until_ms = Some(1);
    let result = super::say(&host, "expired", "c-expired", &expired).await;
    assert!(format!("{:#}", result.unwrap_err()).contains(WITHDRAWN));
    assert!(row(&host, "c-expired").is_none());
    let first = launched("c-late", "late", "late");
    super::say(&host, "late", "c-late", &first).await?;
    assert_eq!(taken("late").await?, no);
    assert!(store.has_open_approval("a").await?);
    let all = store.withdraw_approvals_of_deleted("a", 1_004).await?;
    assert_eq!(all, ["apr-deleted", "apr-late"]);
    assert!(!store.has_open_approval("a").await?);
    for id in ["early", "deleted"] {
        let call = format!("c-{id}");
        let error = super::say(&host, id, &call, &launched(&call, id, id)).await;
        let error = format!("{:#}", error.unwrap_err());
        assert!(error.contains(WITHDRAWN), "{error}");
        assert!(row(&host, &call).is_none());
    }

    // At the same moment.
    let mut fast = 0;
    for round in 0..24 {
        let id = format!("both{round}");
        let call = format!("c-{id}");
        allowed(&store, &id).await?;
        let new = launched(&call, &id, &id);
        let (settled, admitted) = tokio::join!(taken(&id), super::say(&host, &id, &call, &new));
        let settled = settled?;
        assert_eq!(settled == yes, admitted.is_err(), "{id}: {settled:?}");
        assert_eq!(row(&host, &call).is_some(), settled == no, "{id}");
        fast += usize::from(settled == no);
    }
    settle(&host).await?;
    let told = session(&host, "session:a").told;
    // One for each that was taken back by a person, and none for the deletion.
    assert_eq!(told.len(), 2 + 24 - fast);

    let last = host.ledger().read(|db| reads::one(db, "c-late"))?;
    drop(store);
    let host = Arc::into_inner(host).context("the Home is still in use")?;
    host.shutdown().await?;
    drop(host);
    let host = calls_home(home.path()).await?;
    let again = super::say(
        &host,
        "again",
        "c-early",
        &launched("c-early", "early", "early"),
    )
    .await;
    assert!(again.is_err());
    assert!(last.is_some() && row(&host, "c-late") == last);
    host.shutdown().await?;
    Ok(())
}

/// A question speaks only about its own answer. It holds no lease, so it ends none.
#[test]
fn a_question_speaks_for_itself() {
    let outcome = ApprovalNoticeOutcome::Declined;
    let tell = |id: &str, subject: &str, ends| Command::Tell {
        notice: approval_notice_completion_id(id, outcome),
        subject: subject.into(),
        text: "x".into(),
        source: NoticeSource::ApprovalNotice,
        clear_generation: 0,
        ends,
    };
    let may = call_actor::approvals::may_say;
    assert!(may("approvals:s", &tell("a", "a", None)));
    assert!(!may("approvals:s", &tell("a", "b", None)));
    assert!(!may("call:s", &tell("a", "a", None)));
    let call = Work {
        kind: WorkKind::Call,
        id: "a".into(),
    };
    assert!(!may("approvals:s", &tell("a", "a", Some(call))));
}
