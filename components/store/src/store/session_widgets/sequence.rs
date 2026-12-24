//! Random work on widgets whose every answer is written down: writes and
//! clicks that were admitted before a Clear and arrive after it, and what a
//! recovery would still deliver. The rules of a session actor have to give the
//! same answers.
use super::{
    PublishOutcome, WidgetWrite, WriteExtras,
    interactions::StoredInteraction,
    order::{OrderedWidgetWrite, WidgetAdmission},
};
use crate::{
    model::Envelope,
    store::{StorageBackend, Store, fixtures, observed_sql as sql},
};
use anyhow::{Result, bail};
use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Seed and digest, recorded with the tables of the main Store. A new digest
/// means that an answer or a stored row changed.
pub const ANSWERS: [(u64, &str); 3] = [
    (
        1,
        "233e61f9cfd2da2cb725d7e7b42261c8c1e21ebdcfd9a30679b2cc99a3453c5f",
    ),
    (
        2,
        "4f4619fc4cb152339b8766305d522d6d423823c46650892bdbaa13e3962fb6ef",
    ),
    (
        3,
        "ba833c5f5a414ce3c454df04895092c5c5c889c7594c4380847d1b195bce390c",
    ),
];

/// Every line that a recorded run compares.
///
/// # Errors
/// When the database fails. A refusal is an answer.
pub async fn run(store: &Store, seed: u64) -> Result<Vec<String>> {
    let mut run = Sequence {
        store,
        rng: StdRng::seed_from_u64(seed),
        now: 1_000,
        created: 0,
        sessions: Vec::new(),
        gone: HashSet::new(),
        admitted: Vec::new(),
        widgets: 0,
        published: Vec::new(),
        clicks: 0,
        lines: Vec::new(),
    };
    for _ in 0..3 {
        run.session().await?;
    }
    for _ in 0..1_200 {
        run.step().await?;
    }
    for session in run.sessions.clone() {
        run.read(&session).await?;
    }
    Ok(run.lines)
}

struct Sequence<'a> {
    store: &'a Store,
    rng: StdRng,
    now: i64,
    created: usize,
    /// Also those that were deleted.
    sessions: Vec<String>,
    gone: HashSet<String>,
    /// Requests that were admitted and have not arrived yet.
    admitted: Vec<WidgetAdmission>,
    widgets: usize,
    /// Session and ID of those that were published.
    published: Vec<(String, String)>,
    clicks: usize,
    lines: Vec<String>,
}

impl Sequence<'_> {
    async fn session(&mut self) -> Result<()> {
        self.created += 1;
        let id = format!("widgets-{}", self.created);
        self.store.insert_session(&fixtures::session(&id)).await?;
        self.sessions.push(id);
        Ok(())
    }

    fn any_session(&mut self) -> String {
        let from = if self.rng.gen_bool(0.97) {
            self.sessions.len() - 3
        } else {
            0
        };
        self.sessions[from..].choose(&mut self.rng).unwrap().clone()
    }

    fn any_widget(&mut self) -> String {
        let from = self.widgets.saturating_sub(25);
        format!("widget-{}", self.rng.gen_range(from..=self.widgets))
    }

    /// Mostly one of the newest in this session.
    fn widget_of(&mut self, session: &str) -> String {
        let own = self.published.iter().rev().filter(|(of, _)| of == session);
        let own: Vec<_> = own.take(4).map(|(_, id)| id.clone()).collect();
        if self.rng.gen_bool(0.7)
            && let Some(id) = own.choose(&mut self.rng)
        {
            return id.clone();
        }
        self.any_widget()
    }

    fn any_click(&mut self) -> String {
        let from = self.clicks.saturating_sub(10);
        format!("click-{}", self.rng.gen_range(from..=self.clicks))
    }

    /// A write that arrives now: one admitted now, or an earlier one, also
    /// from before a Clear.
    async fn write(&mut self) -> Result<OrderedWidgetWrite> {
        if !self.admitted.is_empty() && self.rng.gen_bool(0.3) {
            let at = self.rng.gen_range(0..self.admitted.len());
            let admission = self.admitted.swap_remove(at);
            return Ok(self.store.order_widget_write(&admission).await);
        }
        let session = self.any_session();
        self.store.widget_write_now(&session).await
    }

    fn document(&mut self) -> Value {
        let image = format!("{:064x}", self.rng.gen_range(0..40));
        json!({"title": format!("Title {}\0", self.now), "image": format!("/api/artifacts/{image}.png")})
    }

    async fn step(&mut self) -> Result<()> {
        // `undelivered_widget_decisions` orders by time alone.
        self.now += 1;
        let line = match self.rng.gen_range(0..100) {
            0..=27 => self.publish().await?,
            28..=45 => self.update().await?,
            46..=63 => self.click().await?,
            64..=67 => self.retire().await?,
            68..=73 => self.echo().await?,
            74..=75 => self.settle().await?,
            76..=83 => {
                let session = self.any_session();
                let admission = self.store.admit_widget_write(&session).await?;
                self.admitted.push(admission.clone());
                format!("admit: {admission:?}")
            }
            84..=88 => self.clear().await?,
            89 => self.flood().await?,
            90 => self.end_session().await?,
            _ => {
                let session = self.any_session();
                return self.read(&session).await;
            }
        };
        self.lines.push(line);
        Ok(())
    }

    async fn publish(&mut self) -> Result<String> {
        let write = self.write().await?;
        let id = if self.rng.gen_bool(0.85) {
            self.widgets += 1;
            format!("widget-{}", self.widgets)
        } else {
            self.any_widget()
        };
        let document = self.document();
        // Whether the images could be stored, and whether anyone asked.
        let (stored, mut asked) = (self.rng.gen_bool(0.9), 0);
        let mut install = || {
            asked += 1;
            if stored { Ok(()) } else { bail!("no space") }
        };
        let extras = WriteExtras {
            before_commit: Some(&mut install),
        };
        let store = self.store;
        let done = store.publish_session_widget(&write, &id, &document, self.now, extras);
        let answer = done.await.map_err(|error| error.to_string());
        if matches!(answer, Ok(PublishOutcome::Committed(_))) {
            self.published.push((write.session_id().into(), id.clone()));
        }
        Ok(format!("publish: {write:?} {id} {asked} {answer:?}"))
    }

    async fn update(&mut self) -> Result<String> {
        let write = self.write().await?;
        let id = self.widget_of(write.session_id());
        let current = self.store.session_widget(write.session_id(), &id).await?;
        let mut revision = current.map_or(1, |widget| widget.revision);
        revision += i64::from(self.rng.gen_bool(0.1));
        let change = if self.rng.gen_bool(0.8) {
            WidgetWrite::Document(self.document())
        } else {
            let summary = self.rng.gen_bool(0.5);
            WidgetWrite::Close(summary.then(|| format!("Summary {}", self.now)))
        };
        let (stored, mut asked) = (self.rng.gen_bool(0.9), 0);
        let mut install = || {
            asked += 1;
            if stored { Ok(()) } else { bail!("no space") }
        };
        let extras = WriteExtras {
            before_commit: Some(&mut install),
        };
        let store = self.store;
        let done = store.update_session_widget(&write, &id, revision, change, self.now, extras);
        let answer = done.await.map_err(|error| error.to_string());
        Ok(format!(
            "update: {write:?} {id} {revision} {asked} {answer:?}"
        ))
    }

    async fn click(&mut self) -> Result<String> {
        let write = self.write().await?;
        let id = self.widget_of(write.session_id());
        let cmid = if self.rng.gen_bool(0.85) {
            self.clicks += 1;
            format!("click-{}", self.clicks)
        } else {
            self.any_click()
        };
        let node = self.rng.gen_range(0..3);
        let record = StoredInteraction {
            cmid: cmid.clone(),
            revision: self.rng.gen_range(1..4),
            node_id: format!("node {node}"),
            group_key: format!("group {}", node / 2),
            signature: format!("signature {node}"),
            labels: vec![format!("Label {node}"), "你好".into()],
            message: format!("Message {}", self.now),
            created_at_ms: self.now,
        };
        let done = self.store.record_widget_interaction(&write, &id, &record);
        let answer = done.await.map_err(|error| error.to_string());
        // The next question of the request, before it queues the prompt.
        let queue = self.store.widget_prompt_deliverable(&write, &cmid).await?;
        Ok(format!("click: {write:?} {id} {cmid} {answer:?} {queue}"))
    }

    async fn retire(&mut self) -> Result<String> {
        let write = self.write().await?;
        let id = self.widget_of(write.session_id());
        let clicks = [self.any_click(), self.any_click()];
        self.store
            .retire_widget_interactions(&write, &id, &clicks)
            .await?;
        Ok(format!("retire: {write:?} {id} {clicks:?}"))
    }

    /// The prompt of a click is in the transcript.
    async fn echo(&mut self) -> Result<String> {
        let (session, cmid) = (self.any_session(), self.any_click());
        if self.gone.contains(&session) {
            return Ok(format!("echo: {session} is gone"));
        }
        let seq = u64::try_from(self.now)?;
        let row = Envelope {
            session_id: session.clone(),
            seq,
            event: serde_json::from_value(json!({"kind": "update", "update": {
                "sessionUpdate": "user_message_chunk",
                "content": {"type": "text", "text": "answer"}}}))?,
            cmid: Some(cmid.clone()),
        };
        let next = HashMap::from([(session.clone(), seq + 1)]);
        self.store.upsert_event_batch(&[row], &next).await?;
        Ok(format!("echo: {session} {cmid}"))
    }

    /// What a commit of `managed_calls/notice_delivery.rs` does to the click.
    async fn settle(&mut self) -> Result<String> {
        const SETTLE: &str = "UPDATE session_widget_interactions SET delivery_settled = TRUE \
             WHERE session_id = $1 AND cmid = $2";
        let (session, cmid) = (self.any_session(), self.any_click());
        macro_rules! settle {
            ($db:expr) => {
                sql::query(SETTLE)
                    .bind(&session)
                    .bind(&cmid)
                    .execute(&$db.pool)
                    .await?
                    .rows_affected()
            };
        }
        let count = match &self.store.backend {
            StorageBackend::Postgres(db) => settle!(db),
            StorageBackend::Sqlite(db) => settle!(db),
        };
        Ok(format!("settle: {session} {cmid} {count}"))
    }

    async fn clear(&mut self) -> Result<String> {
        let session = self.any_session();
        if self.gone.contains(&session) {
            return Ok(format!("clear: {session} is gone"));
        }
        self.store.clear_events(&session, 0).await?;
        let settled = self.store.settled_widget_generation(&session).await?;
        Ok(format!("clear: {session} {settled:?}"))
    }

    /// More widgets than may be open.
    async fn flood(&mut self) -> Result<String> {
        let session = self.any_session();
        let mut answers = Vec::new();
        for _ in 0..=super::OPEN_WIDGETS_PER_SESSION {
            self.widgets += 1;
            let id = format!("widget-{}", self.widgets);
            let write = self.store.widget_write_now(&session).await?;
            let (document, extras) = (json!({"title": "One of many"}), WriteExtras::default());
            let done = self
                .store
                .publish_session_widget(&write, &id, &document, self.now, extras);
            answers.push(match done.await {
                Ok(PublishOutcome::Committed(widget)) => widget.handle,
                other => format!("{:?}", other.map_err(|error| error.to_string())),
            });
        }
        Ok(format!("flood: {session} {}", answers.join(" ")))
    }

    async fn end_session(&mut self) -> Result<String> {
        let at = self.sessions.len() - self.rng.gen_range(1..=3);
        let session = self.sessions[at].clone();
        self.store.delete_session(&session).await?;
        self.gone.insert(session.clone());
        // Its rows go some time later.
        let purged = if self.rng.gen_bool(0.7) {
            self.store.purge_deleted(-1).await?
        } else {
            0
        };
        self.session().await?;
        Ok(format!("delete: {session} {purged}"))
    }

    async fn read(&mut self, session: &str) -> Result<()> {
        let store = self.store;
        let mut found = vec![format!(
            "generation {} settled {:?}",
            store.session_widget_generation(session).await?,
            store.settled_widget_generation(session).await?
        )];
        let mut after = None;
        loop {
            let page = store
                .session_widgets(session, after.as_deref(), true, 50)
                .await?;
            let Some(last) = page.last() else { break };
            after = Some(last.widget_id.clone());
            for widget in page {
                let id = &widget.widget_id;
                let all = store.widget_interactions(session, id, false, 5).await?;
                let active = store.widget_interactions(session, id, true, i64::MAX);
                let active: Vec<_> = active.await?.into_iter().map(|click| click.cmid).collect();
                found.push(format!("{widget:?} {all:?} {active:?}"));
            }
        }
        let open = store.session_widgets(session, None, false, 1_000).await?;
        found.push(format!("open {}", open.len()));
        let click = self.any_click();
        let known = store.widget_interaction(session, &click).await?;
        found.push(format!("{click} {known:?}"));
        for (admission, cmid, message) in store.undelivered_widget_decisions(0).await? {
            // As a start does it: under the admission of the record.
            let write = store.order_widget_write(&admission).await;
            let queue = store.widget_prompt_deliverable(&write, &cmid).await?;
            found.push(format!("undelivered {write:?} {cmid} {message} {queue}"));
        }
        let mut images = HashSet::new();
        match &store.backend {
            StorageBackend::Postgres(db) => {
                super::collect_live_widget_references_pg(&db.pool, &mut images).await?;
            }
            StorageBackend::Sqlite(db) => {
                super::collect_live_widget_references_sqlite(&db.pool, &mut images).await?;
            }
        }
        let mut images: Vec<_> = images.into_iter().collect();
        images.sort_unstable();
        found.push(format!("images {images:?}"));
        let lines = found.into_iter().map(|line| format!("{session}: {line}"));
        self.lines.extend(lines);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    async fn answers(seed: u64, url: &str, dir: &Path) -> Vec<String> {
        let store = Store::connect(url, dir.into()).await.unwrap();
        store.migrate().await.unwrap();
        let lines = run(&store, seed).await.unwrap();
        // To compare them line by line.
        if let Some(dir) = std::env::var_os("WIDGET_ANSWERS") {
            let name = Path::new(&dir).join(format!("{seed}.txt"));
            std::fs::write(name, lines.join("\n")).unwrap();
        }
        lines
    }

    /// The digest of a run that has every kind of answer.
    fn recorded(seed: u64, lines: &[String]) -> String {
        let with = |start: &str, text: &str| {
            let lines = lines.iter().filter(|line| line.starts_with(start));
            lines.filter(|line| line.contains(text)).count()
        };
        let mut missing_kinds = Vec::new();
        for (start, texts) in [
            (
                "publish: ",
                &[
                    "Ok(Committed",
                    "Ok(Exists",
                    "Ok(Cleared",
                    "Ok(Unstored",
                    "Err(",
                ][..],
            ),
            (
                "update: ",
                &[
                    "Ok(Committed",
                    "Ok(Conflict",
                    "Ok(Unknown",
                    "Ok(Closed",
                    "Ok(Cleared",
                    "Ok(Unstored",
                ],
            ),
            // Recorded and to be queued, and late.
            ("click: ", &["Ok(Some(", "Ok(None) false"]),
            ("flood: ", &["Ok(Limit"]),
            ("widgets-", &["undelivered ", "images [\""]),
        ] {
            let missing = texts.iter().filter(|text| with(start, text) == 0);
            missing_kinds.extend(missing.map(|text| format!("{start}{text}")));
        }
        assert!(
            missing_kinds.is_empty(),
            "seed {seed}: no {missing_kinds:?}"
        );
        // A start queues nothing from before a Clear.
        assert_eq!(with("widgets-", "undelivered "), {
            let queued = lines.iter().filter(|line| line.contains(": undelivered "));
            queued.filter(|line| line.ends_with(" true")).count()
        });
        crate::digest::hex_sha256(lines.join("\n").as_bytes())
    }

    #[tokio::test]
    async fn the_answers_about_widgets_are_unchanged() {
        let mut found = Vec::new();
        for (seed, _) in ANSWERS {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("widgets.sqlite");
            let url = format!("sqlite://{}?mode=rwc", path.display());
            found.push(answers(seed, &url, dir.path()).await);
        }
        // Too rare for every seed: a click that came twice.
        let twice = |line: &String| line.starts_with("click: ") && line.contains("Ok(None) true");
        assert!(found.iter().flatten().any(twice));
        let found: Vec<_> = ANSWERS
            .iter()
            .zip(&found)
            .map(|((seed, _), lines)| recorded(*seed, lines))
            .collect();
        assert_eq!(found, ANSWERS.map(|(_, digest)| digest));
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_widget_answers_are_unchanged() {
        let url = std::env::var("MATRIX_TEST_POSTGRES_URL").expect("isolated database URL");
        let dir = tempfile::tempdir().unwrap();
        let (seed, digest) = ANSWERS[0];
        let lines = answers(seed, &url, dir.path()).await;
        assert_eq!(recorded(seed, &lines), digest);
    }
}
