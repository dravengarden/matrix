//! Keeps the copy of a node. One place takes what the main sends, whoever
//! brings it: the line that always asks for more, or the answer to a change.
use super::{
    super::now,
    passing::Way,
    wire::{self, Has, Message, Packed, Rows, What},
};
use crate::join::{
    Joined,
    facts::{News, Store},
    order::Notices,
    restored,
};
use anyhow::{Context, Result, ensure};
use aside::Mutex;
use axum::body::Bytes;
use futures_util::StreamExt;
use ledger::copy::{Applied, Compared, Copy, Increment, Parts, Stage};
use signin::SignIn;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

/// Longer than the main keeps a question without news, and a slow answer.
const PATIENCE: Duration = Duration::from_secs(45);
/// The list of all pages of a large ledger, over a bad line.
const LIST: Duration = Duration::from_secs(600);
/// In one question of a first copy, so that a cut costs little.
const PAGES: usize = 64;
/// So many questions are on the way at once. The line is long.
const QUESTIONS: usize = 8;
/// Text that was erased leaves the log of the copy within this time.
const FOLD: Duration = Duration::from_secs(600);

pub(super) struct Followed {
    pub(super) store: Arc<Store>,
    pub(super) notices: Notices,
    copy: Copy,
    auth: SignIn,
    directory: PathBuf,
    /// One message at a time, whoever brings it.
    taking: Mutex<()>,
    /// What every answer from here is marked with, so that a page knows a ledger
    /// that came back from a backup.
    marked: (Joined, String),
    /// This release can read all that is in the copy.
    known: AtomicBool,
}

/// The first copy of a host, or nothing to do. It goes on where it was cut.
pub(super) async fn first(way: &Way, directory: PathBuf) -> Result<Copy> {
    let here = directory.clone();
    if let Some(copy) = blocking(move || Copy::open(&here)).await? {
        return Ok(copy);
    }
    loop {
        match fetched(way, None, &directory).await {
            Ok((stage, last)) => {
                blocking(move || stage.first(&last)).await?;
                break;
            }
            Err(e) => {
                eprintln!("first copy of the ledger: {e}");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    blocking(move || Copy::open(&directory)?.context("a copy")).await
}

/// Every page that the copy lacks, and the increment that closes them to one
/// state.
async fn fetched(
    way: &Way,
    followed: Option<&Arc<Followed>>,
    directory: &std::path::Path,
) -> Result<(Stage, Increment)> {
    let groups = followed.map(|f| f.copy.groups()).unwrap_or_default();
    let groups = groups.into_iter().flat_map(u64::to_le_bytes).collect();
    let all = way.ask(wire::COMPARE, groups, LIST).await?;
    let all: Compared = wire::open(&all)?;
    let (own, at) = (followed.cloned(), all.at);
    let directory = directory.to_owned();
    let (mut stage, missing) = blocking(move || {
        let mut stage = Stage::open(&directory)?;
        let missing = stage.missing(own.as_deref().map(|f| &f.copy), &all);
        Ok((stage, missing))
    })
    .await?;
    let questions = (missing.chunks(PAGES))
        .map(serde_json::to_vec)
        .collect::<serde_json::Result<Vec<_>>>()?;
    let parts = futures_util::stream::iter(questions)
        .map(|numbers| way.ask(wire::PARTS, numbers, PATIENCE))
        .buffer_unordered(QUESTIONS);
    let mut parts = std::pin::pin!(parts);
    while let Some(part) = parts.next().await {
        let part = part?;
        stage = blocking(move || {
            let pages = Increment::parse(&part)?;
            stage.add(&Parts {
                at: pages.to,
                pages,
            })?;
            Ok(stage)
        })
        .await?;
    }
    let mut has = Has::new(0, at);
    has.stores[0].plain = true;
    let message = way
        .ask(wire::NEXT, serde_json::to_vec(&has)?, PATIENCE)
        .await?;
    let message = Message::parse(&message)?;
    ensure!(
        matches!(message.ledger()?, What::Here(_)),
        "the ledger changed much meanwhile"
    );
    Ok((stage, Increment::parse(&message.ledger)?))
}

#[derive(PartialEq)]
enum Next {
    Ask,
    /// The pages of the copy, or its rows, have to be compared first.
    Pages,
    Rows,
    /// The main is not ready yet.
    Wait,
}

impl Followed {
    pub(super) fn new(
        copy: Copy,
        store: Arc<Store>,
        notices: Notices,
        auth: SignIn,
        directory: PathBuf,
        marked: (Joined, String),
    ) -> Self {
        Self {
            store,
            notices,
            copy,
            auth,
            directory,
            marked,
            taking: Mutex::default(),
            known: AtomicBool::new(false),
        }
    }

    /// Checks whether this release can read what is in the copy. A newer main
    /// may have begun to store more, and then every read goes to the main.
    pub(super) fn look(&self) -> Result<()> {
        if self.marked.0.restore_mark()? != self.marked.1 {
            // As the main, which is another process after that too.
            eprintln!("The ledger was restored. The node starts again.");
            std::process::exit(1);
        }
        let known = self
            .copy
            .journal()
            .read_with(|tx| restored::backup_reader(tx))?;
        let known = matches!(known, ledger::BackupReader::Current);
        if !known {
            eprintln!("The copy needs a newer release. Reads go to the main.");
        }
        self.known.store(known, Ordering::SeqCst);
        self.notices.heard(self.store.stands()?.1);
        Ok(())
    }

    /// Whether the copy answers reads.
    pub(super) fn serves(&self) -> bool {
        self.known.load(Ordering::SeqCst) && self.notices.next() > 0
    }

    /// How old the state is that is here.
    pub(super) fn age_ms(&self) -> u64 {
        self.notices.age_ms().unwrap_or(0)
    }

    pub(super) fn has(&self) -> Has {
        Has::new(self.notices.next(), self.copy.at())
    }

    /// Takes one message. Twice the same, or an older one, changes nothing.
    /// `sent` are the names of the rows that the question listed.
    fn take(&self, bytes: &[u8], sent: Option<&[String]>) -> Result<Next> {
        let message = Message::parse(bytes)?;
        let _one = self.taking.lock().unwrap_or_else(|e| e.into_inner());
        match message.ledger()? {
            What::Nothing => {}
            What::Compare => return Ok(Next::Pages),
            What::Here(_) => {
                if self.copy.apply(&Increment::parse(&message.ledger)?)? == Applied::Gap {
                    return Ok(Next::Pages);
                }
            }
        }
        let (had, order) = (self.notices.next(), message.head.order);
        match message.head.rows {
            Rows::Later => return Ok(Next::Wait),
            Rows::Compare => {
                // The main started again, perhaps as another release.
                self.look()?;
                return Ok(Next::Rows);
            }
            Rows::Here(_) if order <= had => return Ok(Next::Ask),
            Rows::Here(_) if sent.is_none() && message.head.since > had => return Ok(Next::Ask),
            Rows::Here(_) => {}
        }
        let packed = match message.rows.is_empty() {
            true => Packed::default(),
            false => wire::open(&message.rows)?,
        };
        // First what goes: a row that changed is among both.
        let mut facts = Vec::new();
        for place in packed.gone {
            let key = sent.and_then(|names| names.get(place as usize));
            facts.push((key.context("no such row")?.clone(), None));
        }
        let rows = packed.rows.into_iter();
        facts.extend(rows.map(|(key, value)| (key, value.map(String::into_bytes))));
        // Who is signed in no longer, before anything newer is shown.
        for (key, value) in &facts {
            if let Some(name) = key.strip_prefix("p/") {
                let text = value.as_deref().map(std::str::from_utf8).transpose()?;
                self.auth.copy_grant(name, text)?;
            }
        }
        let at_ms = now();
        self.store.put(&News {
            order,
            at_ms,
            facts,
        })?;
        self.notices.heard(at_ms);
        // After a comparison nobody knows what was told meanwhile.
        let changed = sent.is_none().then_some(message.head.changed);
        let changed = changed.map(|all| all.into_iter().filter(|(_, at)| *at > had).collect());
        self.notices.reached(order, changed);
        Ok(Next::Ask)
    }

    /// What came behind the answer to a change. Without it the line brings it.
    pub(super) async fn with_answer(self: Arc<Self>, bytes: Bytes) {
        let _ = blocking(move || self.take(&bytes, None)).await;
    }

    async fn step(self: &Arc<Self>, way: &Way, next: Next) -> Result<Next> {
        if next == Next::Pages {
            let (stage, last) = fetched(way, Some(self), &self.directory).await?;
            let own = self.clone();
            blocking(move || own.copy.finish(stage, &last)).await?;
        }
        let mut has = self.has();
        let mut names = None;
        if next == Next::Rows {
            let own = self.clone();
            let all = blocking(move || own.store.all(wire::sum)).await?;
            has.rows = Some(wire::sums(all.iter().map(|(_, sum)| *sum)));
            names = Some(all.into_iter().map(|(name, _)| name).collect::<Vec<_>>());
        }
        let bytes = way
            .ask(wire::NEXT, serde_json::to_vec(&has)?, PATIENCE)
            .await?;
        let own = self.clone();
        blocking(move || own.take(&bytes, names.as_deref())).await
    }

    /// As long as the process lives. The main may be away for any time.
    pub(super) async fn run(self: Arc<Self>, way: Way, mut stop: watch::Receiver<bool>) {
        let (mut next, mut failed) = (Next::Ask, 0);
        let mut folded = tokio::time::Instant::now();
        loop {
            let step = tokio::select! {
                _ = stop.changed() => return,
                step = self.step(&way, next) => step,
            };
            let pause = match step {
                Ok(then) => {
                    if failed > 0 {
                        eprintln!("the main answers again");
                    }
                    failed = 0;
                    next = then;
                    match next {
                        Next::Wait => Duration::from_secs(1),
                        _ => Duration::ZERO,
                    }
                }
                Err(e) => {
                    if failed == 0 {
                        // Only the kind. It may be the line, a sum or a format.
                        eprintln!("the copy waits for the main: {e}");
                    }
                    next = match e.is::<ledger::copy::Differs>() {
                        true => Next::Pages,
                        false => Next::Ask,
                    };
                    failed += 1;
                    Duration::from_millis(500 * failed.min(8))
                }
            };
            if folded.elapsed() > FOLD {
                folded = tokio::time::Instant::now();
                let own = self.clone();
                let _ = blocking(move || own.copy.fold()).await;
            }
            tokio::select! {
                _ = stop.changed() => return,
                () = tokio::time::sleep(pause) => {}
            }
        }
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work).await?
}
