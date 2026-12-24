//! Random work on pinned documents whose every answer is written down, to
//! compare two ways of storing the same documents and snapshots.
use super::{
    PinnedDocError, PinnedDocInput, PinnedDocPlacementUpdate, PinnedDocPresentedBy,
    PinnedDocRevision, PinnedDocSourceKind, PinnedDocStatus, PinnedDocTitleSource,
    SessionPinnedDoc,
};
use crate::{
    model::Envelope,
    store::{NullableFieldUpdate, ProductUser, Store, fixtures},
};
use anyhow::Result;
use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
use serde_json::json;
use std::{collections::HashMap, fmt::Debug};

pub const OWNERS: [&str; 2] = [
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
];
const FOLDERS: [&str; 3] = ["", "folder-one", "folder-two"];
const NOW: i64 = 1_700_000_000_000;
/// The purge of a session takes its own time, which no record can contain.
const CLOCK: i64 = 1_750_000_000_000;
const MIB: usize = 1024 * 1024;

/// Seed, whether documents are large enough to reach the budget, and the
/// digest. Recorded with the SQL tables as the only place, before the rules
/// moved out of the transactions. A new digest means that an answer or a stored
/// row changed.
pub const ANSWERS: [(u64, bool, &str); 4] = [
    (
        1,
        false,
        "674ce0db5c063fb6669cd917d0b179f5690019a77f6a0f55078fb5d98bad8448",
    ),
    (
        2,
        false,
        "3646138c54d39efc2d1939f1b1634d66eba35f9df6a762b5e3f2a0cb437d2df4",
    ),
    (
        3,
        false,
        "548e8ee8d2d56c7d7838cbeebb1df582090a6676d2a2555d3caaf14a10d47261",
    ),
    (
        4,
        true,
        "3433b81bf4cd4fb9a420a8d028bf46027101f3e1a50b31af554d88821366cbc5",
    ),
];

/// Every line that a recorded run compares.
///
/// # Errors
/// When the database fails. A refusal is an answer.
pub async fn run(store: &Store, seed: u64, large: bool) -> Result<Vec<String>> {
    let mut run = Sequence::start(store, seed, large).await?;
    run.steps(if large { 150 } else { 900 }).await?;
    let mut lines = run.lines;
    lines.extend(rows(store).await?);
    Ok(lines)
}

fn answer<T: Debug>(result: Result<T>) -> Result<String> {
    match result {
        Ok(value) => Ok(plain(&format!("{value:?}"))),
        Err(error) => match error.downcast_ref::<PinnedDocError>() {
            Some(refused) => Ok(format!("refused {refused:?}")),
            None => Err(error),
        },
    }
}

/// Hide the times of the real clock.
fn plain(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    for part in line.split_inclusive(|c: char| !c.is_ascii_digit()) {
        let number = part.trim_end_matches(|c: char| !c.is_ascii_digit());
        let clock = number.len() == 13 && number.parse().is_ok_and(|time: i64| time >= CLOCK);
        text.push_str(if clock { "clock" } else { number });
        text.push_str(&part[number.len()..]);
    }
    text
}

/// A few texts, so that documents share snapshots. The large ones differ in
/// what follows the limit, or have a character across it.
fn text(number: usize, large: bool) -> String {
    if !large {
        return format!("text {number}\n你好\0");
    }
    match number {
        0 => "a".repeat(4 * MIB),
        1 => "a".repeat(4 * MIB + 9),
        2 => format!("b{}", "é".repeat(2 * MIB)),
        _ => char::from(b'a' + u8::try_from(number).unwrap_or(0))
            .to_string()
            .repeat(4 * MIB - number),
    }
}

/// # Errors
/// When the database fails.
pub async fn add_owners(store: &Store) -> Result<()> {
    for owner in OWNERS {
        store
            .insert_user(&ProductUser {
                id: owner.into(),
                username: owner.into(),
                password_algo: "none".into(),
                password_hash: "unavailable".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
                disabled_at_ms: None,
            })
            .await?;
    }
    Ok(())
}

/// A run that can go on with another Store of the same data.
pub struct Sequence<'a> {
    store: &'a Store,
    rng: StdRng,
    large: bool,
    now: i64,
    created: usize,
    /// By owner; also those that were deleted.
    sessions: [Vec<String>; 2],
    /// Of all owners, also those that are gone.
    docs: Vec<String>,
    /// In the sidebar without a session.
    detached: Vec<String>,
    pub lines: Vec<String>,
}

impl<'a> Sequence<'a> {
    /// # Errors
    /// When the database fails.
    pub async fn start(store: &'a Store, seed: u64, large: bool) -> Result<Sequence<'a>> {
        add_owners(store).await?;
        let mut run = Self {
            store,
            rng: StdRng::seed_from_u64(seed),
            large,
            now: NOW,
            created: 0,
            sessions: Default::default(),
            docs: Vec::new(),
            detached: Vec::new(),
            lines: Vec::new(),
        };
        for owner in 0..OWNERS.len() {
            for _ in 0..2 {
                run.session(owner).await?;
            }
        }
        Ok(run)
    }

    /// Go on after a restart.
    pub fn on(self, store: &Store) -> Sequence<'_> {
        Sequence {
            store,
            rng: self.rng,
            large: self.large,
            now: self.now,
            created: self.created,
            sessions: self.sessions,
            docs: self.docs,
            detached: self.detached,
            lines: self.lines,
        }
    }

    /// # Errors
    /// When the database fails. A refusal is an answer.
    pub async fn steps(&mut self, count: usize) -> Result<()> {
        for _ in 0..count {
            self.step().await?;
        }
        Ok(())
    }

    /// A new session with messages that can be pinned.
    async fn session(&mut self, owner: usize) -> Result<()> {
        self.created += 1;
        let id = format!("sess-{}", self.created);
        let mut meta = fixtures::session(&id);
        meta.owner_user_id = Some(OWNERS[owner].into());
        meta.owner_username = Some(OWNERS[owner].into());
        self.store.insert_session(&meta).await?;
        let mut rows = Vec::new();
        for (seq, message) in [(0, "one"), (1, "one"), (2, "two")] {
            rows.push(Envelope {
                session_id: id.clone(),
                seq,
                event: serde_json::from_value(json!({"kind": "update", "update": {
                    "sessionUpdate": "agent_message_chunk", "messageId": message,
                    "content": {"type": "text", "text": "answer"}}}))?,
                cmid: None,
            });
        }
        let next = HashMap::from([(id.clone(), 3)]);
        self.store.upsert_event_batch(&rows, &next).await?;
        self.sessions[owner].push(id);
        Ok(())
    }

    fn any_session(&mut self, owner: usize) -> String {
        // Mostly the newest ones of this owner, sometimes a stranger's.
        let other = self.rng.gen_bool(0.05);
        let list = &self.sessions[if other { 1 - owner } else { owner }];
        let from = if self.rng.gen_bool(0.9) {
            list.len() - 2
        } else {
            0
        };
        list[from..].choose(&mut self.rng).unwrap().clone()
    }

    fn any_doc(&mut self) -> String {
        if self.rng.gen_bool(0.1)
            && let Some(id) = self.detached.choose(&mut self.rng)
        {
            return id.clone();
        }
        let from = self.docs.len().saturating_sub(40);
        let known = self.docs[from..].choose(&mut self.rng).cloned();
        known
            .filter(|_| self.rng.gen_bool(0.97))
            .unwrap_or_else(|| "doc-absent".into())
    }

    fn some(&mut self, name: &str) -> Option<String> {
        let number = self.rng.gen_range(0..3);
        (number > 0).then(|| format!("{name} {number}"))
    }

    fn revision(&mut self) -> PinnedDocRevision {
        PinnedDocRevision {
            machine_id: self.some("machine"),
            branch: self.some("branch"),
            worktree_head_sha: self.some("head"),
            closed_commit_sha: self.rng.gen_bool(0.1).then(|| format!("c{}", self.now)),
            revision_label: format!("Revision {}", self.now - NOW),
            spec_digest: self.some("digest"),
        }
    }

    fn input(&mut self) -> PinnedDocInput {
        use {
            PinnedDocPresentedBy as By, PinnedDocSourceKind as From, PinnedDocTitleSource as Title,
        };
        PinnedDocInput {
            presented_by: *[By::Human, By::Agent].choose(&mut self.rng).unwrap(),
            source_kind: *[
                From::VascoSpec,
                From::WorkspaceFile,
                From::SessionMessage,
                From::DraftRef,
                From::PluginResource,
            ]
            .choose(&mut self.rng)
            .unwrap(),
            title: format!("Title {}", self.now - NOW),
            title_source: *[Title::Controller, Title::Agent, Title::Human]
                .choose(&mut self.rng)
                .unwrap(),
            summary: self.some("summary"),
            change_id: self.some("change"),
            workspace_path: self.some("path"),
            message_id: self.some("message"),
            draft_id: self.some("draft"),
            // The tables want all four for a resource of a Plugin.
            resource_plugin_id: Some("plugin".into()),
            resource_kind: Some("issue".into()),
            resource_uri: Some("uri".into()),
            resource_key: Some("key".into()),
            request_feedback: self.rng.gen_bool(0.5),
            revision: self.revision(),
        }
    }

    fn content(&mut self) -> (usize, String, bool) {
        let number = self.rng.gen_range(0..if self.large { 14 } else { 12 });
        let truncated = self.rng.gen_bool(0.1);
        (number, text(number, self.large), truncated)
    }

    fn placement(&mut self) -> PinnedDocPlacementUpdate {
        let rng = &mut self.rng;
        let mut update = PinnedDocPlacementUpdate::default();
        if rng.gen_bool(0.6) {
            update.status = Some(
                *[PinnedDocStatus::Active, PinnedDocStatus::Unpinned]
                    .choose(rng)
                    .unwrap(),
            );
        }
        update.promoted_to_sidebar = rng.gen_bool(0.4).then(|| rng.gen_bool(0.6));
        update.sidebar_folder_id = rng
            .gen_bool(0.4)
            .then(|| (*FOLDERS.choose(rng).unwrap()).into());
        if rng.gen_bool(0.2) {
            update.trashed_at_ms = NullableFieldUpdate::Set(rng.gen_bool(0.6).then_some(self.now));
        }
        update.closed_commit_sha = rng.gen_bool(0.1).then(|| format!("p{}", self.now));
        if rng.gen_bool(0.3) {
            let card = rng.gen_bool(0.7);
            update.card_id = NullableFieldUpdate::Set(card.then(|| format!("card-{}", self.now)));
            update.card_event_seq = NullableFieldUpdate::Set(card.then_some(self.now - NOW));
        }
        update
    }

    /// One change, and now and then every way to read.
    async fn step(&mut self) -> Result<()> {
        // Some changes happen at the same time.
        self.now += i64::from(self.rng.gen_bool(0.8));
        let owner = usize::from(self.rng.gen_bool(0.3));
        let (name, line) = match self.rng.gen_range(0..100) {
            0..=39 => ("create", self.create(owner).await?),
            40..=50 => ("update", self.update(owner).await?),
            51..=60 => ("refresh", self.refresh(owner).await?),
            61..=83 => ("place", self.place(owner).await?),
            84..=88 => ("delete", self.delete(owner).await?),
            89..=91 => ("expire", self.expire().await?),
            92..=94 => ("folder", self.folder(owner).await?),
            95 => ("remove session", self.end_session(owner).await?),
            96..=97 => ("purge", self.purge().await?),
            _ => ("message", self.message(owner).await?),
        };
        self.lines.push(format!("{owner} {name}: {line}"));
        if self.rng.gen_bool(0.1) {
            self.read(owner).await?;
        }
        Ok(())
    }

    fn note(&mut self, result: &Result<SessionPinnedDoc>) {
        if let Ok(doc) = result
            && !self.docs.contains(&doc.id)
        {
            self.docs.push(doc.id.clone());
        }
    }

    async fn write(&mut self, owner: usize, session: &str, id: Option<&str>) -> Result<String> {
        let (input, (number, text, truncated)) = (self.input(), self.content());
        let result = self
            .store
            .create_or_update_pinned_doc_preview(
                OWNERS[owner],
                session,
                id,
                &input,
                &text,
                truncated,
                self.now,
            )
            .await;
        self.note(&result);
        Ok(format!(
            "{session} {number} {truncated} {}",
            answer(result)?
        ))
    }

    async fn create(&mut self, owner: usize) -> Result<String> {
        let session = self.any_session(owner);
        self.write(owner, &session, None).await
    }

    async fn update(&mut self, owner: usize) -> Result<String> {
        let id = self.any_doc();
        let doc = self.store.get_pinned_doc(OWNERS[owner], &id).await?;
        let own = doc.and_then(|doc| doc.session_id);
        let session = match own.filter(|_| self.rng.gen_bool(0.9)) {
            Some(session) => session,
            None => self.any_session(owner),
        };
        let line = self.write(owner, &session, Some(&id)).await?;
        Ok(format!("{id} {line}"))
    }

    async fn refresh(&mut self, owner: usize) -> Result<String> {
        let id = self.any_doc();
        let (revision, (number, text, truncated)) = (self.revision(), self.content());
        let result = self
            .store
            .refresh_pinned_doc_snapshot_preview(
                OWNERS[owner],
                &id,
                &revision,
                &text,
                truncated,
                self.now,
            )
            .await;
        Ok(format!("{id} {number} {truncated} {}", answer(result)?))
    }

    async fn place(&mut self, owner: usize) -> Result<String> {
        let (id, update) = (self.any_doc(), self.placement());
        let result = self
            .store
            .update_pinned_doc_placement(OWNERS[owner], &id, &update, self.now)
            .await;
        Ok(format!("{id} {update:?} {}", answer(result)?))
    }

    async fn delete(&mut self, owner: usize) -> Result<String> {
        let id = self.any_doc();
        let result = self.store.delete_pinned_doc(OWNERS[owner], &id).await;
        Ok(format!("{id} {}", answer(result)?))
    }

    async fn expire(&mut self) -> Result<String> {
        let cutoff = self.now - self.rng.gen_range(0..60);
        let result = self.store.purge_expired_unpinned_docs(cutoff).await;
        Ok(format!("{} {}", cutoff - NOW, answer(result)?))
    }

    async fn folder(&mut self, owner: usize) -> Result<String> {
        let folder = *FOLDERS.choose(&mut self.rng).unwrap();
        let result = self
            .store
            .clear_sidebar_folder_for_pinned_docs(OWNERS[owner], folder, self.now)
            .await;
        Ok(format!("{folder} {}", answer(result)?))
    }

    async fn end_session(&mut self, owner: usize) -> Result<String> {
        let list = &self.sessions[owner];
        let id = list[list.len() - self.rng.gen_range(1..=2)].clone();
        self.store.delete_session(&id).await?;
        self.session(owner).await?;
        Ok(id)
    }

    async fn purge(&mut self) -> Result<String> {
        // Two purges at the same millisecond would leave the order open.
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
        let count = self.store.purge_deleted(-1).await?;
        let sessions = self.sessions.iter().flatten().cloned().collect();
        let missing = self.store.missing_sessions(sessions).await?;
        anyhow::ensure!(missing.unknown.is_empty(), "a purge without a note");
        self.store.forget_pins_of_purged_sessions().await?;
        self.detached.clear();
        for owner in OWNERS {
            let docs = self.store.list_sidebar_pinned_docs(owner).await?;
            let detached = docs.into_iter().filter(|doc| doc.session_id.is_none());
            self.detached.extend(detached.map(|doc| doc.id));
        }
        Ok(count.to_string())
    }

    async fn message(&mut self, owner: usize) -> Result<String> {
        let session = self.any_session(owner);
        let mut line = session.clone();
        for message in ["one", "two", "three"] {
            let anchor = self
                .store
                .pinned_doc_message_anchor(OWNERS[owner], &session, message)
                .await;
            line = format!("{line} {}", answer(anchor)?);
        }
        Ok(line)
    }

    async fn read(&mut self, owner: usize) -> Result<()> {
        let (user, session, id) = (OWNERS[owner], self.any_session(owner), self.any_doc());
        let store = self.store;
        let doc = store.get_pinned_doc(user, &id).await?;
        for sha in doc.iter().flat_map(|doc| {
            [
                Some(doc.snapshot_sha.clone()),
                doc.previous_snapshot_sha.clone(),
            ]
        }) {
            let sha = sha.unwrap_or_else(|| "absent".into());
            let found = store.get_pinned_doc_snapshot(user, &sha).await?;
            let found = found.map(|found| {
                assert_eq!(
                    crate::digest::hex_sha256(&found.content_bytes),
                    found.sha256
                );
                (
                    found.sha256,
                    found.byte_len,
                    found.truncated,
                    found.created_at_ms,
                )
            });
            self.lines
                .push(format!("{owner} snapshot: {sha} {found:?}"));
        }
        for (name, list) in [
            ("one", doc.into_iter().collect()),
            (
                "tabs",
                store.list_session_pinned_docs(user, &session).await?,
            ),
            (
                "feedback",
                store
                    .list_session_pending_feedback_docs(user, &session)
                    .await?,
            ),
            ("sidebar", store.list_sidebar_pinned_docs(user).await?),
        ] {
            let line = answer(Ok(list))?;
            self.lines.push(format!("{owner} {name}: {session} {line}"));
        }
        let deleted = store.pinned_doc_origin_deleted(user, &session).await?;
        self.lines
            .push(format!("{owner} deleted: {session} {deleted}"));
        Ok(())
    }
}

/// Every document and snapshot of all owners.
///
/// # Errors
/// When the database fails.
pub async fn rows(store: &Store) -> Result<Vec<String>> {
    let rows = store.all_pin_rows().await?;
    let docs = rows.docs.iter().map(|doc| {
        let status = match doc.status {
            PinnedDocStatus::Active => "active",
            PinnedDocStatus::Unpinned => "unpinned",
        };
        format!(
            "{} {} {} {status} {} {} {} {} {}",
            doc.owner_user_id,
            doc.id,
            doc.session_id.as_deref().unwrap_or("-"),
            doc.sidebar_folder_id,
            doc.snapshot_sha,
            doc.previous_snapshot_sha.as_deref().unwrap_or("-"),
            doc.created_at_ms,
            doc.updated_at_ms
        )
    });
    let snapshots = rows.snapshots.iter().map(|(owner, snapshot)| {
        format!(
            "{owner} {} {} {} {}",
            snapshot.sha256,
            snapshot.byte_len,
            if snapshot.truncated { "cut" } else { "whole" },
            snapshot.created_at_ms
        )
    });
    let mut lines = Vec::new();
    for found in [docs.collect::<Vec<_>>(), snapshots.collect()] {
        let mut found: Vec<_> = found.iter().map(|line| plain(line)).collect();
        found.sort_unstable();
        lines.append(&mut found);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::short_id;
    use std::path::Path;

    async fn answers(seed: u64, large: bool, url: &str, dir: &Path) -> Vec<String> {
        let store = Store::connect(url, dir.into()).await.unwrap();
        store.migrate().await.unwrap();
        let lines = short_id::seeded(seed, run(&store, seed, large)).await;
        let lines = lines.unwrap();
        // To compare them line by line.
        if let Some(dir) = std::env::var_os("PIN_ANSWERS") {
            let name = Path::new(&dir).join(format!("{seed}.txt"));
            std::fs::write(name, lines.join("\n")).unwrap();
        }
        lines
    }

    /// The digest of a run that has every kind of answer.
    fn recorded(seed: u64, large: bool, lines: &[String]) -> String {
        let with = |text: &str| lines.iter().filter(|line| line.contains(text)).count();
        for change in ["create", "update", "refresh", "place"] {
            let all = with(&format!(" {change}: "));
            let refused = lines
                .iter()
                .filter(|line| line.contains(&format!(" {change}: ")) && line.contains("refused "));
            let refused = refused.count();
            assert!(
                refused > 0 && refused < all,
                "{seed} {change} {refused}/{all}"
            );
        }
        for refusal in ["SessionNotFound", "NotFound"] {
            assert!(with(&format!("refused {refusal}")) > 0, "{seed} {refusal}");
        }
        if large {
            assert!(with("refused SnapshotBudgetExceeded") > 0, "{seed}");
        } else {
            assert!(with("refused ActiveLimit") > 0, "{seed}");
            assert!(with("refused Detached") > 0, "{seed}");
            assert!(with(" expire: ") > 0 && with(" folder: ") > 0, "{seed}");
            assert!(with(" purge: ") > 0 && with("clock") > 0, "{seed}");
        }
        crate::digest::hex_sha256(lines.join("\n").as_bytes())
    }

    fn compare(found: &[String]) {
        let found: Vec<_> = found.iter().map(String::as_str).collect();
        assert_eq!(found, ANSWERS.map(|(.., digest)| digest));
    }

    #[tokio::test]
    async fn the_answers_of_the_pinned_documents_are_unchanged() {
        let mut found = Vec::new();
        for (seed, large, _) in ANSWERS {
            let dir = tempfile::tempdir().unwrap();
            let url = format!(
                "sqlite://{}?mode=rwc",
                dir.path().join("pins.sqlite").display()
            );
            found.push(answers(seed, large, &url, dir.path()).await);
        }
        let found: Vec<_> = ANSWERS
            .iter()
            .zip(&found)
            .map(|((seed, large, _), lines)| recorded(*seed, *large, lines))
            .collect();
        compare(&found);
    }

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_tables_of_the_pinned_documents() {
        fn scan(dir: &Path, root: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan(&path, root, found);
                } else if path.extension().is_some_and(|kind| kind == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let sql = ["FROM ", "INTO ", "UPDATE ", "JOIN ", "ON "]
                        .iter()
                        .any(|word| {
                            ["session_pinned_docs", "session_doc_snapshots"]
                                .iter()
                                .any(|table| text.contains(&format!("{word}{table}")))
                        });
                    if sql || text.contains("\"session_pinned_docs\"") {
                        let name = path.strip_prefix(root).unwrap().to_string_lossy();
                        found.push(name.into_owned());
                    }
                }
            }
        }
        let components = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut found = Vec::new();
        scan(components, components, &mut found);
        found.sort();
        assert_eq!(
            found,
            [
                // A trial on a private copy.
                "server-runtime/src/server/home_domains/tests/real_rows.rs",
                // That a move leaves nothing new there.
                "server-runtime/src/server/principal/tests/pins.rs",
                // PostgreSQL to SQLite.
                "store/src/store/copy.rs",
                // Names of the tables only. The move of a session leaves them alone.
                "store/src/store/session_export.rs",
                "store/src/store/session_pinned_docs/queries.rs",
                // This list.
                "store/src/store/session_pinned_docs/sequence.rs",
                "store/src/store/session_pinned_docs/tests.rs",
            ]
        );
    }

    macro_rules! postgres {
        ($name:ident, $index:literal) => {
            #[tokio::test]
            #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
            async fn $name() {
                let url = std::env::var("MATRIX_TEST_POSTGRES_URL").expect("isolated database URL");
                let dir = tempfile::tempdir().unwrap();
                let (seed, large, digest) = ANSWERS[$index];
                let lines = answers(seed, large, &url, dir.path()).await;
                assert_eq!(recorded(seed, large, &lines), digest);
            }
        };
    }
    postgres!(postgres_pinned_docs_answers_are_unchanged, 0);
    postgres!(postgres_large_pinned_docs_answers_are_unchanged, 3);
}
