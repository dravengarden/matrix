use crate::store::observed_sql as sql;
use sha2::{Digest as _, Sha256};

use super::*;
use crate::model::short_id;
use crate::store::{ProductUser, TestPool, fixtures::session};

const OWNER_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OWNER_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SESSION_A: &str = "sess-doc-a";
const SESSION_B: &str = "sess-doc-b";
const SESSION_C: &str = "sess-doc-c";
const NOW: i64 = 1_700_000_000_000;

async fn fixture(url: &str, root: &std::path::Path) -> Store {
    let store = Store::connect(url, root.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    for (owner, username) in [(OWNER_A, "docs-a"), (OWNER_B, "docs-b")] {
        store
            .insert_user(&ProductUser {
                id: owner.into(),
                username: username.into(),
                password_algo: "argon2id".into(),
                password_hash: "fixture-hash".into(),
                created_at_ms: NOW,
                updated_at_ms: NOW,
                disabled_at_ms: None,
            })
            .await
            .unwrap();
    }
    for (id, owner, username) in [
        (SESSION_A, OWNER_A, "docs-a"),
        (SESSION_B, OWNER_A, "docs-a"),
        (SESSION_C, OWNER_B, "docs-b"),
    ] {
        let mut meta = session(id);
        meta.owner_user_id = Some(owner.into());
        meta.owner_username = Some(username.into());
        store.insert_session(&meta).await.unwrap();
    }
    store
}

fn input() -> PinnedDocInput {
    PinnedDocInput {
        presented_by: PinnedDocPresentedBy::Agent,
        source_kind: PinnedDocSourceKind::VascoSpec,
        title: "A reviewable plan".into(),
        title_source: PinnedDocTitleSource::Agent,
        summary: Some("Agent summary".into()),
        change_id: Some("chg-abcdefgh".into()),
        workspace_path: Some("specs/changes/chg-abcdefgh/plan.md".into()),
        message_id: None,
        draft_id: None,
        resource_plugin_id: None,
        resource_kind: None,
        resource_uri: None,
        resource_key: None,
        request_feedback: false,
        revision: PinnedDocRevision {
            revision_label: "Revision 1".into(),
            spec_digest: Some("digest-1".into()),
            machine_id: Some("hawk".into()),
            branch: Some("feature/plan".into()),
            worktree_head_sha: Some("head-1".into()),
            closed_commit_sha: None,
        },
    }
}

fn sha(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

fn assert_error<T: std::fmt::Debug>(result: Result<T>, expected: PinnedDocError) {
    let error = result.unwrap_err();
    assert_eq!(error.downcast_ref(), Some(&expected), "{error:?}");
}

async fn pin(
    store: &Store,
    owner: &str,
    session: &str,
    content: &str,
    time: i64,
) -> SessionPinnedDoc {
    store
        .create_or_update_pinned_doc(owner, session, None, &input(), content, time)
        .await
        .unwrap()
}

async fn read_doc(store: &Store, owner: &str, id: &str) -> SessionPinnedDoc {
    store.get_pinned_doc(owner, id).await.unwrap().unwrap()
}

async fn snapshot(store: &Store, owner: &str, digest: &str) -> SessionDocSnapshot {
    store
        .get_pinned_doc_snapshot(owner, digest)
        .await
        .unwrap()
        .unwrap()
}

async fn assert_no_snapshot(store: &Store, owner: &str, digest: &str) {
    assert!(
        store
            .get_pinned_doc_snapshot(owner, digest)
            .await
            .unwrap()
            .is_none(),
        "snapshot {digest} remains"
    );
}

async fn patch(
    store: &Store,
    owner: &str,
    id: &str,
    update: &PinnedDocPlacementUpdate,
    now: i64,
) -> SessionPinnedDoc {
    store
        .update_pinned_doc_placement(owner, id, update, now)
        .await
        .unwrap()
}

async fn refresh(
    store: &Store,
    owner: &str,
    id: &str,
    content: &str,
    now: i64,
) -> SessionPinnedDoc {
    store
        .refresh_pinned_doc_snapshot(owner, id, &input().revision, content, now)
        .await
        .unwrap()
}

async fn unpin(store: &Store, owner: &str, id: &str, now: i64) -> SessionPinnedDoc {
    patch(
        store,
        owner,
        id,
        &PinnedDocPlacementUpdate {
            status: Some(PinnedDocStatus::Unpinned),
            ..Default::default()
        },
        now,
    )
    .await
}

async fn stats(store: &Store, owner: &str) -> (i64, i64) {
    let query = "SELECT COUNT(*), COALESCE(SUM(byte_len), 0) FROM session_doc_snapshots \
                  WHERE owner_user_id = $1";
    match store.test_pool() {
        TestPool::Postgres(pool) => sql::query_as(query).bind(owner).fetch_one(pool).await,
        TestPool::Sqlite(pool) => sql::query_as(query).bind(owner).fetch_one(pool).await,
    }
    .unwrap()
}

/// Simulate an orphan left by older data/import. Admission must count only
/// referenced snapshots and a subsequent successful ref mutation collects it.
async fn seed_orphan(store: &Store, owner: &str, content: &str) -> String {
    let digest = sha(content);
    let query = "INSERT INTO session_doc_snapshots \
                  (owner_user_id, sha256, content_bytes, byte_len, truncated, created_at_ms) \
                  VALUES ($1, $2, $3, $4, FALSE, $5)";
    macro_rules! insert {
        ($pool:expr) => {
            sql::query(query)
                .bind(owner)
                .bind(&digest)
                .bind(content.as_bytes())
                .bind(i32::try_from(content.len()).unwrap())
                .bind(NOW)
                .execute($pool)
                .await
                .unwrap()
        };
    }
    match store.test_pool() {
        TestPool::Postgres(pool) => {
            insert!(pool);
        }
        TestPool::Sqlite(pool) => {
            insert!(pool);
        }
    }
    digest
}

async fn crud_contract(store: &Store) {
    // Agent presentations must not replace the separate human-only spec pin.
    store
        .set_session_active_spec(SESSION_A, Some("chg-human"), NOW)
        .await
        .unwrap();
    let body = "# Review\n你好\0\n";
    let doc = pin(store, OWNER_A, SESSION_A, body, NOW).await;
    assert!(short_id::is_prefixed_crockford(
        &doc.id,
        "doc",
        short_id::TIER_M
    ));
    assert_eq!(doc.owner_user_id, OWNER_A);
    assert_eq!(doc.session_id.as_deref(), Some(SESSION_A));
    assert_eq!(doc.status, PinnedDocStatus::Active);
    assert_eq!(doc.presented_by, PinnedDocPresentedBy::Agent);
    assert_eq!(doc.title_source, PinnedDocTitleSource::Agent);
    assert_eq!(doc.source_kind, PinnedDocSourceKind::VascoSpec);
    assert_eq!(doc.title, input().title);
    assert_eq!(doc.summary, input().summary);
    assert_eq!(doc.spec_digest, input().revision.spec_digest);
    assert_eq!(doc.change_id, input().change_id);
    assert_eq!(doc.workspace_path, input().workspace_path);
    assert_eq!(doc.worktree_head_sha, input().revision.worktree_head_sha);
    assert_eq!(doc.created_at_ms, NOW);
    assert_eq!(doc.updated_at_ms, NOW);
    assert_eq!(doc.snapshot_sha, sha(body));
    assert!(doc.previous_snapshot_sha.is_none());
    assert!(!doc.promoted_to_sidebar);
    assert!(doc.sidebar_folder_id.is_empty());
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, doc);
    let stored = snapshot(store, OWNER_A, &doc.snapshot_sha).await;
    assert_eq!(stored.content_bytes, body.as_bytes());
    assert_eq!(stored.created_at_ms, NOW);
    assert_eq!(stored.byte_len, i32::try_from(body.len()).unwrap());
    assert!(!stored.truncated);
    assert_eq!(
        store
            .list_session_pinned_docs(OWNER_A, SESSION_A)
            .await
            .unwrap(),
        vec![doc.clone()]
    );
    assert!(
        store
            .list_sidebar_pinned_docs(OWNER_A)
            .await
            .unwrap()
            .is_empty()
    );

    assert_owner_scope(store, &doc).await;
    assert_presentation_update(store, &doc).await;
    assert_eq!(
        store
            .get_session_active_spec(SESSION_A)
            .await
            .unwrap()
            .as_deref(),
        Some("chg-human")
    );
}

async fn assert_presentation_update(store: &Store, doc: &SessionPinnedDoc) {
    // Placement and closed/card metadata are independent of a presentation.
    let placed = patch(
        store,
        OWNER_A,
        &doc.id,
        &PinnedDocPlacementUpdate {
            promoted_to_sidebar: Some(true),
            sidebar_folder_id: Some("folder-a".into()),
            trashed_at_ms: NullableFieldUpdate::Set(Some(NOW + 1)),
            closed_commit_sha: Some("closing-commit".into()),
            card_id: NullableFieldUpdate::Set(Some("card-1".into())),
            card_event_seq: NullableFieldUpdate::Set(Some(42)),
            ..Default::default()
        },
        NOW + 1,
    )
    .await;

    let mut replacement = input();
    replacement.title = "Updated review".into();
    replacement.revision.revision_label = "Revision 2".into();
    let updated = store
        .create_or_update_pinned_doc(
            OWNER_A,
            SESSION_A,
            Some(&doc.id),
            &replacement,
            "# updated",
            NOW + 2,
        )
        .await
        .unwrap();
    assert_eq!(updated.id, doc.id);
    assert_eq!(updated.created_at_ms, doc.created_at_ms);
    assert_eq!(updated.title, replacement.title);
    assert_eq!(updated.revision_label, "Revision 2");
    assert_eq!(
        updated.previous_snapshot_sha.as_deref(),
        Some(doc.snapshot_sha.as_str())
    );
    assert_eq!(updated.closed_commit_sha, placed.closed_commit_sha);
    assert_eq!(updated.card_id, placed.card_id);
    assert_eq!(updated.card_event_seq, placed.card_event_seq);
    assert_eq!(updated.trashed_at_ms, placed.trashed_at_ms);
    assert_eq!(updated.sidebar_folder_id, placed.sidebar_folder_id);
    assert!(updated.promoted_to_sidebar);
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, updated);
    assert_eq!(
        store.list_sidebar_pinned_docs(OWNER_A).await.unwrap(),
        vec![updated.clone()]
    );
    assert_folder_and_nullable_fields(store, &updated).await;
}

async fn assert_owner_scope(store: &Store, doc: &SessionPinnedDoc) {
    assert!(
        store
            .get_pinned_doc(OWNER_B, &doc.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_no_snapshot(store, OWNER_B, &doc.snapshot_sha).await;
    assert!(
        store
            .list_session_pinned_docs(OWNER_B, SESSION_A)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!store.delete_pinned_doc(OWNER_B, &doc.id).await.unwrap());
    assert_error(
        store
            .update_pinned_doc_placement(
                OWNER_B,
                &doc.id,
                &PinnedDocPlacementUpdate::default(),
                NOW,
            )
            .await,
        PinnedDocError::NotFound,
    );
    assert_error(
        store
            .refresh_pinned_doc_snapshot(OWNER_B, &doc.id, &input().revision, "wrong owner", NOW)
            .await,
        PinnedDocError::NotFound,
    );
    for (owner, session, id, error) in [
        (OWNER_B, SESSION_A, None, PinnedDocError::SessionNotFound),
        (
            OWNER_B,
            SESSION_C,
            Some(doc.id.as_str()),
            PinnedDocError::NotFound,
        ),
        (
            OWNER_A,
            SESSION_B,
            Some(doc.id.as_str()),
            PinnedDocError::NotFound,
        ),
        (
            OWNER_A,
            SESSION_A,
            Some("doc-missing"),
            PinnedDocError::NotFound,
        ),
        (
            OWNER_A,
            "sess-absent",
            None,
            PinnedDocError::SessionNotFound,
        ),
    ] {
        assert_error(
            store
                .create_or_update_pinned_doc(owner, session, id, &input(), "unwritten", NOW)
                .await,
            error,
        );
    }
    assert_no_snapshot(store, OWNER_A, &sha("unwritten")).await;
    assert_no_snapshot(store, OWNER_B, &sha("unwritten")).await;
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, *doc);
}

async fn assert_folder_and_nullable_fields(store: &Store, doc: &SessionPinnedDoc) {
    // Folder ids are scoped by owner even if callers supply the same id.
    let other = pin(store, OWNER_B, SESSION_C, "other", NOW).await;
    let other = patch(
        store,
        OWNER_B,
        &other.id,
        &PinnedDocPlacementUpdate {
            promoted_to_sidebar: Some(true),
            sidebar_folder_id: Some("folder-a".into()),
            ..Default::default()
        },
        NOW + 2,
    )
    .await;
    assert_eq!(
        store
            .clear_sidebar_folder_for_pinned_docs(OWNER_A, "folder-a", NOW + 3)
            .await
            .unwrap(),
        1
    );
    let moved = read_doc(store, OWNER_A, &doc.id).await;
    assert!(moved.sidebar_folder_id.is_empty());
    assert_eq!(moved.trashed_at_ms, doc.trashed_at_ms);
    assert_eq!(moved.updated_at_ms, NOW + 3);
    assert_eq!(read_doc(store, OWNER_B, &other.id).await, other);
    assert_eq!(
        store.list_sidebar_pinned_docs(OWNER_B).await.unwrap(),
        vec![other]
    );

    let restored = patch(
        store,
        OWNER_A,
        &doc.id,
        &PinnedDocPlacementUpdate {
            trashed_at_ms: NullableFieldUpdate::Set(None),
            card_id: NullableFieldUpdate::Set(None),
            card_event_seq: NullableFieldUpdate::Set(None),
            closed_commit_sha: Some("stale-closing-commit".into()),
            ..Default::default()
        },
        NOW + 4,
    )
    .await;
    assert!(restored.trashed_at_ms.is_none());
    assert!(restored.card_id.is_none());
    assert!(restored.card_event_seq.is_none());
    assert_eq!(restored.closed_commit_sha, doc.closed_commit_sha);
    assert_eq!(
        store
            .clear_sidebar_folder_for_pinned_docs(OWNER_A, "", NOW + 5)
            .await
            .unwrap(),
        0
    );
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, restored);
}

async fn cap_contract(store: &Store) {
    let first = pin(store, OWNER_A, SESSION_A, "shared", NOW).await;
    for i in 1..MAX_ACTIVE_PINS_PER_SESSION - 1 {
        pin(store, OWNER_A, SESSION_A, "shared", NOW + i).await;
    }
    let input = input();
    // A cap check outside the write transaction could admit both contenders.
    let (left, right) = tokio::join!(
        store.create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &input, "left", NOW + 30),
        store.create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &input, "right", NOW + 30),
    );
    let last = match (left, right) {
        (Ok(doc), Err(error)) | (Err(error), Ok(doc)) => {
            assert_eq!(error.downcast_ref(), Some(&PinnedDocError::ActiveLimit));
            doc
        }
        results => panic!("expected exactly one admitted pin: {results:?}"),
    };
    assert_eq!(
        store
            .list_session_pinned_docs(OWNER_A, SESSION_A)
            .await
            .unwrap()
            .len(),
        usize::try_from(MAX_ACTIVE_PINS_PER_SESSION).unwrap()
    );
    assert_error(
        store
            .create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &input, "over cap", NOW + 31)
            .await,
        PinnedDocError::ActiveLimit,
    );
    assert_no_snapshot(store, OWNER_A, &sha("over cap")).await;

    let edited = store
        .create_or_update_pinned_doc(
            OWNER_A,
            SESSION_A,
            Some(&first.id),
            &input,
            "existing edit",
            NOW + 32,
        )
        .await
        .unwrap();
    assert_eq!(edited.previous_snapshot_sha, Some(first.snapshot_sha));
    refresh(store, OWNER_A, &edited.id, "existing reload", NOW + 33).await;
    // Other sessions have their own active-pin allotment.
    pin(store, OWNER_A, SESSION_B, "different session", NOW + 34).await;

    unpin(store, OWNER_A, &last.id, NOW + 35).await;
    assert_eq!(
        read_doc(store, OWNER_A, &last.id).await.status,
        PinnedDocStatus::Unpinned
    );
    pin(store, OWNER_A, SESSION_A, "new active slot", NOW + 36).await;
    let activate = PinnedDocPlacementUpdate {
        status: Some(PinnedDocStatus::Active),
        ..Default::default()
    };
    assert_error(
        store
            .update_pinned_doc_placement(OWNER_A, &last.id, &activate, NOW + 37)
            .await,
        PinnedDocError::ActiveLimit,
    );
    // A retained inactive doc is still an existing doc: refreshing it doesn't
    // allocate a slot or implicitly re-activate it.
    assert_eq!(
        refresh(store, OWNER_A, &last.id, "retained update", NOW + 38)
            .await
            .status,
        PinnedDocStatus::Unpinned
    );
    unpin(store, OWNER_A, &first.id, NOW + 39).await;
    let reactivated = patch(store, OWNER_A, &last.id, &activate, NOW + 40).await;
    assert_eq!(reactivated.status, PinnedDocStatus::Active);
    assert_eq!(reactivated.id, last.id);
}

async fn truncation_contract(store: &Store) {
    let exact = "x".repeat(MAX_SNAPSHOT_BYTES);
    let doc = pin(store, OWNER_A, SESSION_A, &exact, NOW).await;
    assert!(!snapshot(store, OWNER_A, &doc.snapshot_sha).await.truncated);
    let longer = format!("{exact}extra");
    let truncated_doc = pin(store, OWNER_A, SESSION_A, &longer, NOW + 1).await;
    assert_eq!(truncated_doc.snapshot_sha, doc.snapshot_sha);
    let deduped = snapshot(store, OWNER_A, &doc.snapshot_sha).await;
    assert_eq!(deduped.content_bytes, exact.as_bytes());
    assert!(deduped.truncated);
    assert_eq!(deduped.created_at_ms, NOW);
    assert_eq!(deduped.sha256, sha(&exact));
    // The exact same digest for a different owner is not affected.
    let other = pin(store, OWNER_B, SESSION_C, &exact, NOW + 2).await;
    assert!(
        !snapshot(store, OWNER_B, &other.snapshot_sha)
            .await
            .truncated
    );
    refresh(store, OWNER_A, &doc.id, &exact, NOW + 3).await;
    assert!(snapshot(store, OWNER_A, &doc.snapshot_sha).await.truncated);

    // Cut in the middle of a multibyte scalar, rather than storing broken UTF-8.
    let prefix = "a".repeat(MAX_SNAPSHOT_BYTES - 1);
    let multibyte = format!("{prefix}你好");
    let split = pin(store, OWNER_A, SESSION_B, &multibyte, NOW + 4).await;
    let stored = snapshot(store, OWNER_A, &split.snapshot_sha).await;
    assert!(stored.truncated);
    assert_eq!(stored.byte_len, i32::try_from(prefix.len()).unwrap());
    assert_eq!(String::from_utf8(stored.content_bytes).unwrap(), prefix);
    assert_eq!(split.snapshot_sha, sha(&prefix));
}

fn chunk(letter: char) -> String {
    letter.to_string().repeat(MAX_SNAPSHOT_BYTES)
}

async fn budget_contract(store: &Store) {
    // Six distinct current snapshots plus one previous-only reference = 28 MiB.
    let mut docs = Vec::new();
    for letter in 'a'..='f' {
        docs.push(pin(store, OWNER_A, SESSION_A, &chunk(letter), NOW).await);
    }
    // This unique snapshot is retained even when its pin is no longer active.
    unpin(store, OWNER_A, &docs[5].id, NOW + 1).await;
    refresh(store, OWNER_A, &docs[0].id, &chunk('g'), NOW + 1).await;
    let orphan = seed_orphan(store, OWNER_A, &chunk('z')).await;
    assert_eq!(
        stats(store, OWNER_A).await.1,
        MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER
    );

    // Race different sessions of the same owner for the last 4 MiB. A
    // session-only lock would miss this owner-wide admission race.
    let input = input();
    let left_body = chunk('h');
    let right_body = chunk('i');
    let (left, right) = tokio::join!(
        store.create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &input, &left_body, NOW + 2),
        store.create_or_update_pinned_doc(OWNER_A, SESSION_B, None, &input, &right_body, NOW + 2),
    );
    let rejected = match (left, right) {
        (Ok(_), Err(error)) => {
            assert_eq!(
                error.downcast_ref(),
                Some(&PinnedDocError::SnapshotBudgetExceeded)
            );
            sha(&right_body)
        }
        (Err(error), Ok(_)) => {
            assert_eq!(
                error.downcast_ref(),
                Some(&PinnedDocError::SnapshotBudgetExceeded)
            );
            sha(&left_body)
        }
        results => panic!("expected exactly one admitted snapshot: {results:?}"),
    };
    assert_no_snapshot(store, OWNER_A, &rejected).await;
    assert_no_snapshot(store, OWNER_A, &orphan).await;
    assert_eq!(
        stats(store, OWNER_A).await,
        (8, MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER)
    );
    // Duplicate references do not consume additional bytes, even when one
    // duplicate is retained unpinned. The previous-only 'a' still counts.
    let dup = pin(store, OWNER_A, SESSION_B, &chunk('b'), NOW + 3).await;
    unpin(store, OWNER_A, &dup.id, NOW + 4).await;
    assert_eq!(
        stats(store, OWNER_A).await,
        (8, MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER)
    );
    assert_error(
        store
            .create_or_update_pinned_doc(OWNER_A, SESSION_B, None, &input, "new byte", NOW + 5)
            .await,
        PinnedDocError::SnapshotBudgetExceeded,
    );
    assert_no_snapshot(store, OWNER_A, &sha("new byte")).await;
    // Both Reload and an approval/presentation update can go above 32 MiB.
    let refilled = refresh(store, OWNER_A, &docs[2].id, &chunk('j'), NOW + 6).await;
    assert_eq!(
        refilled.previous_snapshot_sha,
        Some(docs[2].snapshot_sha.clone())
    );
    assert!(stats(store, OWNER_A).await.1 > MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER);
    let mut approval = input.clone();
    approval.revision.revision_label = "Approved revision".into();
    approval.revision.closed_commit_sha = Some("closed-by-approval".into());
    let approved = store
        .create_or_update_pinned_doc(
            OWNER_A,
            SESSION_A,
            Some(&docs[1].id),
            &approval,
            &chunk('k'),
            NOW + 7,
        )
        .await
        .unwrap();
    assert_eq!(
        approved.closed_commit_sha,
        approval.revision.closed_commit_sha
    );
    assert_eq!(approved.revision_label, approval.revision.revision_label);
    assert!(stats(store, OWNER_A).await.1 > MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER);
    assert_error(
        store
            .create_or_update_pinned_doc(OWNER_A, SESSION_B, None, &input, &chunk('b'), NOW + 8)
            .await,
        PinnedDocError::SnapshotBudgetExceeded,
    );
    refresh(store, OWNER_A, &docs[2].id, &chunk('l'), NOW + 9).await;
    assert_no_snapshot(store, OWNER_A, &docs[2].snapshot_sha).await;
    // Another owner can still use the same content, in a private budget.
    pin(store, OWNER_B, SESSION_C, &chunk('b'), NOW + 10).await;
    assert_eq!(
        stats(store, OWNER_B).await,
        (1, i64::try_from(MAX_SNAPSHOT_BYTES).unwrap())
    );
}

async fn gc_and_retention_contract(store: &Store) {
    let doc = pin(store, OWNER_A, SESSION_A, "version 1", NOW).await;
    let shared = pin(store, OWNER_A, SESSION_B, "version 1", NOW).await;
    let other = pin(store, OWNER_B, SESSION_C, "version 1", NOW).await;
    let second = refresh(store, OWNER_A, &doc.id, "version 2", NOW + 1).await;
    assert_eq!(
        second.previous_snapshot_sha.as_deref(),
        Some(doc.snapshot_sha.as_str())
    );
    let third = refresh(store, OWNER_A, &doc.id, "version 3", NOW + 2).await;
    assert_eq!(
        third.previous_snapshot_sha.as_deref(),
        Some(second.snapshot_sha.as_str())
    );
    // version 1 is no longer this doc's previous, but another pin refers to it.
    snapshot(store, OWNER_A, &shared.snapshot_sha).await;
    assert!(store.delete_pinned_doc(OWNER_A, &shared.id).await.unwrap());
    assert!(!store.delete_pinned_doc(OWNER_A, &shared.id).await.unwrap());
    assert_no_snapshot(store, OWNER_A, &doc.snapshot_sha).await;
    snapshot(store, OWNER_B, &other.snapshot_sha).await;

    // A no-content-change reload preserves the useful diff and created_at.
    let same = refresh(store, OWNER_A, &doc.id, "version 3", NOW + 3).await;
    assert_eq!(same.previous_snapshot_sha, third.previous_snapshot_sha);
    assert_eq!(
        snapshot(store, OWNER_A, &same.snapshot_sha)
            .await
            .created_at_ms,
        NOW + 2
    );
    let fourth = refresh(store, OWNER_A, &doc.id, "version 4", NOW + 4).await;
    assert_no_snapshot(store, OWNER_A, &second.snapshot_sha).await;
    assert_eq!(fourth.previous_snapshot_sha, Some(third.snapshot_sha));

    // One exactly at the retention boundary, one just inside, and an old
    // active doc. The expired doc's previous and current rows are reclaimed.
    let cutoff = NOW + 5;
    unpin(store, OWNER_A, &doc.id, cutoff).await;
    let newer = pin(store, OWNER_A, SESSION_A, "retained", NOW).await;
    unpin(store, OWNER_A, &newer.id, cutoff + 1).await;
    let active = pin(store, OWNER_A, SESSION_A, "old active", NOW).await;
    let clock = cutoff + UNPINNED_RETENTION_MS;
    assert_eq!(
        store
            .purge_expired_unpinned_docs(clock - UNPINNED_RETENTION_MS)
            .await
            .unwrap(),
        1
    );
    assert!(
        store
            .get_pinned_doc(OWNER_A, &doc.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_no_snapshot(store, OWNER_A, &fourth.snapshot_sha).await;
    assert_no_snapshot(
        store,
        OWNER_A,
        fourth.previous_snapshot_sha.as_deref().unwrap(),
    )
    .await;
    assert_eq!(
        read_doc(store, OWNER_A, &newer.id).await.status,
        PinnedDocStatus::Unpinned
    );
    assert_eq!(
        store
            .list_session_pinned_docs(OWNER_A, SESSION_A)
            .await
            .unwrap(),
        vec![active.clone()]
    );
    assert_eq!(
        store.purge_expired_unpinned_docs(cutoff + 1).await.unwrap(),
        1
    );
    assert_no_snapshot(store, OWNER_A, &newer.snapshot_sha).await;
    assert!(store.delete_pinned_doc(OWNER_A, &active.id).await.unwrap());
    assert_eq!(stats(store, OWNER_A).await, (0, 0));
    assert_eq!(stats(store, OWNER_B).await.0, 1);
}

async fn session_purge_contract(store: &Store) {
    let local = pin(store, OWNER_A, SESSION_A, "session-only previous", NOW).await;
    let local = refresh(store, OWNER_A, &local.id, "session-only current", NOW + 1).await;
    let promoted = pin(store, OWNER_A, SESSION_A, "sidebar previous", NOW).await;
    let promoted = refresh(store, OWNER_A, &promoted.id, "sidebar current", NOW + 1).await;
    let promoted = patch(
        store,
        OWNER_A,
        &promoted.id,
        &PinnedDocPlacementUpdate {
            promoted_to_sidebar: Some(true),
            sidebar_folder_id: Some("folder-x".into()),
            trashed_at_ms: NullableFieldUpdate::Set(Some(NOW + 2)),
            ..Default::default()
        },
        NOW + 2,
    )
    .await;
    // A doc in another session shares a snapshot that would otherwise be
    // removed by purge; another owner has its own copy of the same bytes.
    let keep = pin(store, OWNER_A, SESSION_B, "session-only previous", NOW).await;
    let other = pin(store, OWNER_B, SESSION_C, "session-only current", NOW).await;
    let orphan = seed_orphan(store, OWNER_A, "orphan to collect").await;
    store.delete_session(SESSION_A).await.unwrap();
    assert_eq!(store.purge_deleted(3).await.unwrap(), 0);
    assert_eq!(read_doc(store, OWNER_A, &promoted.id).await, promoted);
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert!(
        store
            .get_pinned_doc(OWNER_A, &local.id)
            .await
            .unwrap()
            .is_none()
    );
    assert_no_snapshot(store, OWNER_A, &local.snapshot_sha).await;
    assert_no_snapshot(store, OWNER_A, &orphan).await;
    snapshot(store, OWNER_A, &keep.snapshot_sha).await;
    snapshot(store, OWNER_B, &other.snapshot_sha).await;
    let detached = read_doc(store, OWNER_A, &promoted.id).await;
    assert!(detached.session_id.is_none());
    assert!(detached.updated_at_ms > promoted.updated_at_ms);
    let mut expected = promoted.clone();
    expected.session_id = None;
    expected.updated_at_ms = detached.updated_at_ms;
    assert_eq!(detached, expected);
    snapshot(store, OWNER_A, &promoted.snapshot_sha).await;
    snapshot(
        store,
        OWNER_A,
        promoted.previous_snapshot_sha.as_deref().unwrap(),
    )
    .await;
    assert_eq!(
        store.list_sidebar_pinned_docs(OWNER_A).await.unwrap(),
        vec![detached.clone()]
    );
    assert!(
        store
            .list_session_pinned_docs(OWNER_A, SESSION_A)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .list_session_pinned_docs(OWNER_A, SESSION_B)
            .await
            .unwrap(),
        vec![keep]
    );
    assert_error(
        store
            .create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &input(), "late pin", NOW)
            .await,
        PinnedDocError::SessionNotFound,
    );
    assert_error(
        store
            .refresh_pinned_doc_snapshot(
                OWNER_A,
                &detached.id,
                &input().revision,
                "late reload",
                NOW,
            )
            .await,
        PinnedDocError::Detached,
    );
    assert!(
        store
            .delete_pinned_doc(OWNER_A, &detached.id)
            .await
            .unwrap()
    );
    assert_eq!(stats(store, OWNER_A).await.0, 1);
}

async fn reject_snapshot_gc(store: &Store) {
    match store.test_pool() {
        TestPool::Postgres(_) => {
            store
                .execute_for_test(
                    "CREATE FUNCTION reject_doc_gc() RETURNS trigger LANGUAGE plpgsql AS $$
                 BEGIN RAISE EXCEPTION 'fixture rejects GC'; END; $$",
                )
                .await
                .unwrap();
            store
                .execute_for_test(
                    "CREATE TRIGGER reject_doc_gc BEFORE DELETE ON session_doc_snapshots
                 FOR EACH ROW EXECUTE FUNCTION reject_doc_gc()",
                )
                .await
                .unwrap();
        }
        TestPool::Sqlite(_) => {
            store
                .execute_for_test(
                    "CREATE TRIGGER reject_doc_gc BEFORE DELETE ON session_doc_snapshots
                 BEGIN SELECT RAISE(ABORT, 'fixture rejects GC'); END",
                )
                .await
                .unwrap();
        }
    }
}

async fn atomic_gc_contract(store: &Store) {
    let doc = pin(store, OWNER_A, SESSION_A, "first", NOW).await;
    let doc = refresh(store, OWNER_A, &doc.id, "second", NOW + 1).await;
    let orphan = seed_orphan(store, OWNER_A, "orphan for rollback").await;
    reject_snapshot_gc(store).await;
    assert!(
        store
            .create_or_update_pinned_doc(
                OWNER_A,
                SESSION_B,
                None,
                &input(),
                "not admitted",
                NOW + 2,
            )
            .await
            .is_err()
    );
    assert!(
        store
            .list_session_pinned_docs(OWNER_A, SESSION_B)
            .await
            .unwrap()
            .is_empty()
    );
    assert_no_snapshot(store, OWNER_A, &sha("not admitted")).await;
    snapshot(store, OWNER_A, &orphan).await;
    assert!(
        store
            .create_or_update_pinned_doc(
                OWNER_A,
                SESSION_A,
                Some(&doc.id),
                &input(),
                "not updated",
                NOW + 2,
            )
            .await
            .is_err()
    );
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, doc);
    assert_no_snapshot(store, OWNER_A, &sha("not updated")).await;
    assert!(
        store
            .refresh_pinned_doc_snapshot(OWNER_A, &doc.id, &input().revision, "third", NOW + 2,)
            .await
            .is_err()
    );
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, doc);
    assert_no_snapshot(store, OWNER_A, &sha("third")).await;
    assert_eq!(stats(store, OWNER_A).await.0, 3);
    assert!(store.delete_pinned_doc(OWNER_A, &doc.id).await.is_err());
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, doc);

    let unpinned = unpin(store, OWNER_A, &doc.id, NOW + 3).await;
    assert!(store.purge_expired_unpinned_docs(NOW + 3).await.is_err());
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, unpinned);
    store.delete_session(SESSION_A).await.unwrap();
    assert!(store.purge_deleted(-1).await.is_err());
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, unpinned);
    let drop_trigger = match store.test_pool() {
        TestPool::Postgres(_) => "DROP TRIGGER reject_doc_gc ON session_doc_snapshots",
        TestPool::Sqlite(_) => "DROP TRIGGER reject_doc_gc",
    };
    store.execute_for_test(drop_trigger).await.unwrap();
    // The failed transaction did not lose the session or its pins.
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert_eq!(stats(store, OWNER_A).await, (0, 0));
}

macro_rules! parity_tests {
    ($contract:ident, $sqlite:ident) => {
        #[tokio::test]
        async fn $sqlite() {
            let root = tempfile::tempdir().unwrap();
            let url = format!("sqlite://{}", root.path().join("docs.sqlite3").display());
            let store = fixture(&url, root.path()).await;
            $contract(&store).await;
        }
    };
}

parity_tests!(crud_contract, sqlite_pinned_docs_crud);
parity_tests!(cap_contract, sqlite_pinned_docs_active_cap);
parity_tests!(truncation_contract, sqlite_pinned_docs_truncation);
parity_tests!(budget_contract, sqlite_pinned_docs_budget);
parity_tests!(gc_and_retention_contract, sqlite_pinned_docs_gc_retention);
parity_tests!(session_purge_contract, sqlite_pinned_docs_session_purge);
async fn promoted_survival_and_detached_demotion_contract(store: &Store) {
    // Promoted sidebar docs survive the 7-day unpinned retention sweep (both
    // while attached to a live session and after session purge detaches them),
    // keeping both current and previous snapshots intact.
    let doc = pin(store, OWNER_A, SESSION_A, "sidebar v1", NOW).await;
    let doc = refresh(store, OWNER_A, &doc.id, "sidebar v2", NOW + 1).await;
    let doc = patch(
        store,
        OWNER_A,
        &doc.id,
        &PinnedDocPlacementUpdate {
            promoted_to_sidebar: Some(true),
            sidebar_folder_id: Some("folder-keep".into()),
            ..Default::default()
        },
        NOW + 2,
    )
    .await;
    let doc = unpin(store, OWNER_A, &doc.id, NOW + 3).await;
    let after_retention = NOW + UNPINNED_RETENTION_MS + 10_000;
    assert_eq!(
        store
            .purge_expired_unpinned_docs(after_retention)
            .await
            .unwrap(),
        0
    );
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, doc);
    assert_eq!(
        snapshot(store, OWNER_A, &doc.snapshot_sha)
            .await
            .content_bytes,
        b"sidebar v2"
    );
    assert_eq!(
        snapshot(
            store,
            OWNER_A,
            doc.previous_snapshot_sha.as_deref().unwrap()
        )
        .await
        .content_bytes,
        b"sidebar v1"
    );

    // Purging the originating session detaches the promoted doc; a subsequent
    // unpinned retention sweep still preserves it and its snapshots.
    store.delete_session(SESSION_A).await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    let detached = read_doc(store, OWNER_A, &doc.id).await;
    assert_eq!(detached.session_id, None);
    assert!(detached.promoted_to_sidebar);
    assert_eq!(
        store
            .purge_expired_unpinned_docs(detached.updated_at_ms + UNPINNED_RETENTION_MS + 10_000)
            .await
            .unwrap(),
        0
    );
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, detached);
    assert_eq!(
        snapshot(store, OWNER_A, &detached.snapshot_sha)
            .await
            .content_bytes,
        b"sidebar v2"
    );

    // Demoting a detached doc from the sidebar would orphan it; reject with
    // PinnedDocError::Detached under the owner lock so it stays reachable.
    let err = store
        .update_pinned_doc_placement(
            OWNER_A,
            &doc.id,
            &PinnedDocPlacementUpdate {
                promoted_to_sidebar: Some(false),
                ..Default::default()
            },
            detached.updated_at_ms + 1,
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<PinnedDocError>(),
        Some(&PinnedDocError::Detached)
    );
    assert!(read_doc(store, OWNER_A, &doc.id).await.promoted_to_sidebar);
}

async fn pending_feedback_docs_contract(store: &Store) {
    let mut pending = input();
    pending.request_feedback = true;
    pending.title = "Needs feedback".into();
    let doc_pending = store
        .create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &pending, "# pending", NOW)
        .await
        .unwrap();
    assert!(doc_pending.request_feedback);

    let mut informational = input();
    informational.request_feedback = false;
    informational.title = "FYI only".into();
    let _doc_fyi = store
        .create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &informational, "# fyi", NOW + 1)
        .await
        .unwrap();

    let mut human = input();
    human.presented_by = PinnedDocPresentedBy::Human;
    human.request_feedback = true;
    human.title = "Human pin".into();
    let _doc_human = store
        .create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &human, "# human", NOW + 2)
        .await
        .unwrap();

    let listed = store
        .list_session_pending_feedback_docs(OWNER_A, SESSION_A)
        .await
        .unwrap();
    assert_eq!(listed, vec![doc_pending.clone()]);
    assert!(
        store
            .list_session_pending_feedback_docs(OWNER_B, SESSION_A)
            .await
            .unwrap()
            .is_empty()
    );

    unpin(store, OWNER_A, &doc_pending.id, NOW + 3).await;
    assert!(
        store
            .list_session_pending_feedback_docs(OWNER_A, SESSION_A)
            .await
            .unwrap()
            .is_empty()
    );
}

parity_tests!(atomic_gc_contract, sqlite_pinned_docs_atomic_gc);
parity_tests!(
    promoted_survival_and_detached_demotion_contract,
    sqlite_pinned_docs_promoted_survival_and_detached_demotion
);
#[tokio::test]
async fn sqlite_pinned_docs_pending_feedback() {
    let root = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", root.path().join("docs.sqlite3").display());
    let store = fixture(&url, root.path()).await;
    pending_feedback_docs_contract(&store).await;
}

async fn plugin_resource_contract(store: &Store) -> SessionPinnedDoc {
    let mut resource = input();
    resource.source_kind = PinnedDocSourceKind::PluginResource;
    resource.change_id = None;
    resource.workspace_path = None;
    resource.resource_plugin_id = Some("review-plugin".into());
    resource.resource_kind = Some("issue".into());
    resource.resource_uri = Some("https://example.com/issues/42".into());
    resource.resource_key = Some("issue-42".into());
    let doc = store
        .create_or_update_pinned_doc(OWNER_A, SESSION_A, None, &resource, "original", NOW)
        .await
        .unwrap();
    assert_eq!(doc.source_kind, resource.source_kind);
    assert_eq!(doc.resource_plugin_id, resource.resource_plugin_id);
    assert_eq!(doc.resource_kind, resource.resource_kind);
    assert_eq!(doc.resource_uri, resource.resource_uri);
    assert_eq!(doc.resource_key, resource.resource_key);
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, doc);
    resource.resource_key = Some("issue-43".into());
    let updated = store
        .create_or_update_pinned_doc(
            OWNER_A,
            SESSION_A,
            Some(&doc.id),
            &resource,
            "updated",
            NOW + 1,
        )
        .await
        .unwrap();
    assert_eq!(updated.resource_key, resource.resource_key);
    assert_eq!(updated.previous_snapshot_sha, Some(doc.snapshot_sha));
    assert_eq!(read_doc(store, OWNER_A, &doc.id).await, updated);
    for index in 0..4 {
        let mut invalid = resource.clone();
        match index {
            0 => invalid.resource_plugin_id = None,
            1 => invalid.resource_kind = None,
            2 => invalid.resource_uri = None,
            _ => invalid.resource_key = None,
        }
        for id in [None, Some(updated.id.as_str())] {
            let error = store
                .create_or_update_pinned_doc(OWNER_A, SESSION_A, id, &invalid, "invalid", NOW + 2)
                .await
                .unwrap_err();
            let db = error
                .downcast_ref::<sqlx::Error>()
                .unwrap()
                .as_database_error()
                .unwrap();
            assert_eq!(db.kind(), sqlx::error::ErrorKind::CheckViolation);
        }
    }
    assert_eq!(
        store
            .list_session_pinned_docs(OWNER_A, SESSION_A)
            .await
            .unwrap(),
        vec![updated.clone()]
    );
    updated
}

#[tokio::test]
async fn sqlite_pinned_docs_plugin_resource() {
    let root = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", root.path().join("docs.sqlite3").display());
    let store = fixture(&url, root.path()).await;
    plugin_resource_contract(&store).await;
}
