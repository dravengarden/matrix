//! Keeps the copy of a node. One place takes what the main sends, whoever
//! brings it: the line that always asks for more, or the answer to a change.
use super::{
    super::now,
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
use ledger::copy::{Another, Applied, Compared, Copy, Increment, Parts, Stage, lost};
use node_wire::passing::Way;
use signin::SignIn;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, watch};

/// Longer than the main keeps a question without news.
const PATIENCE: Duration = Duration::from_secs(45);
/// The list of all pages of a large ledger, over a bad line.
const LIST: Duration = Duration::from_secs(600);
/// In one question of a first copy, so that a cut costs little.
const PAGES: usize = 64;
/// Text that was erased leaves the log of the copy within this time.
const FOLD: Duration = Duration::from_secs(600);

/// Who signed out is refused here within two seconds, as long as the main can
/// say so. Without a word from it for so long nobody reads from this copy.
const UNHEARD_MS: u64 = 60 * 60_000;

/// The rows and earlier answers, beside the copy.
pub(super) const STORE: &str = "node.sqlite";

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
    /// The rows that are here belong to this position of the ledger or a later
    /// one. After a loss of power the copy can be behind them.
    needs: u64,
    /// The copy is of another ledger than the main's, or damaged. Nothing is
    /// read from it any more, and this process ends.
    left: AtomicBool,
    leaves: Notify,
    /// An answer from here was another one than that of the main.
    differs: AtomicBool,
    /// The main found that it told something wrong. Until the next comparison.
    compares: AtomicBool,
    /// No stream goes on from here: nothing is read from the copy now.
    shut: Arc<watch::Sender<bool>>,
}

/// Beside a copy that must not be read again.
const LEFT: &str = "left";

/// After this nobody reads that copy, whatever happens in between.
pub(super) fn leave(directory: &Path) -> Result<()> {
    std::fs::write(directory.join(LEFT), "")
        // Without a position it is compared with the main before it is read.
        .or_else(|_| std::fs::remove_file(directory.join("position")))
        .context("the copy cannot be marked")
}

/// At the start: all that came from the main goes with a copy that was left,
/// also who was signed in.
pub(super) fn clear(directory: &Path, auth: &SignIn) -> Result<()> {
    if !directory.join(LEFT).try_exists()? {
        return Ok(());
    }
    for (name, _) in auth.grants()? {
        auth.copy_grant(&name, None)?;
    }
    for end in ["-shm", "-wal", ""] {
        match std::fs::remove_file(directory.join(format!("{STORE}{end}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Copy::forget(directory)?;
    Ok(std::fs::remove_file(directory.join(LEFT))?)
}

/// The first copy of a host, or nothing to do. It goes on where it was cut, and
/// a copy that cannot be opened is made anew.
pub(super) async fn first(way: &Way, directory: PathBuf) -> Copy {
    for tries in 1.. {
        match opened(way, &directory).await {
            Ok(copy) => return copy,
            Err(e) => eprintln!("first copy of the ledger: {e}"),
        }
        clock::sleep(Duration::from_secs(2 * tries.min(15))).await;
    }
    unreachable!("it tries for ever")
}

async fn opened(way: &Way, directory: &Path) -> Result<Copy> {
    let here = directory.to_owned();
    let copy = blocking(move || {
        Copy::open(&here).or_else(|e| {
            eprintln!("The copy cannot be opened and is made anew: {e}");
            Copy::forget(&here)?;
            Ok(None)
        })
    });
    if let Some(copy) = copy.await? {
        return Ok(copy);
    }
    let (stage, last) = fetched(way, None, directory).await?;
    let here = directory.to_owned();
    blocking(move || {
        stage.first(&last)?;
        Copy::open(&here)?.context("a copy")
    })
    .await
}

/// Every page that the copy lacks, and the increment that closes them to one
/// state.
async fn fetched(
    way: &Way,
    followed: Option<&Arc<Followed>>,
    directory: &Path,
) -> Result<(Stage, Increment)> {
    let groups = followed.map(|f| f.copy.groups()).unwrap_or_default();
    let groups = groups.into_iter().flat_map(u64::to_le_bytes).collect();
    let all = way.ask(super::COMPARE, groups, LIST).await?;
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
        .map(|numbers| way.ask(super::PARTS, numbers, PATIENCE))
        .buffer_unordered(way.at_once());
    let mut parts = std::pin::pin!(parts);
    while let Some(part) = parts.next().await {
        let part = part.inspect_err(|_| way.went(false))?;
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
    way.went(true);
    let mut has = Has::new(0, at);
    has.stores[0].plain = true;
    let message = way
        .ask(super::NEXT, serde_json::to_vec(&has)?, PATIENCE)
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
        shut: Arc<watch::Sender<bool>>,
    ) -> Result<Self> {
        Ok(Self {
            needs: store.ledger()?,
            left: AtomicBool::new(false),
            leaves: Notify::new(),
            differs: AtomicBool::new(false),
            compares: AtomicBool::new(false),
            shut,
            store,
            notices,
            copy,
            auth,
            directory,
            marked,
            taking: Mutex::default(),
            known: AtomicBool::new(false),
        })
    }

    fn leave(&self, why: &anyhow::Error) {
        if !self.left.swap(true, Ordering::SeqCst) {
            eprintln!("The copy is made anew: {why}");
            if let Err(e) = leave(&self.directory) {
                eprintln!("{e}");
            }
            self.leaves.notify_one();
        }
    }

    /// Checks whether this release can read what is in the copy. A newer main
    /// may have begun to store more, and then every read goes to the main.
    pub(super) fn look(&self) -> Result<()> {
        if self.marked.0.restore_mark()? != self.marked.1 {
            return Err(Another.into());
        }
        let known = self.copy.journal().read_with(|tx| restored::readable(tx))?;
        if !known {
            eprintln!("The copy needs a newer release. Reads go to the main.");
        }
        self.known.store(known, Ordering::SeqCst);
        self.notices.heard(self.store.stands()?.1);
        Ok(())
    }

    /// Whether the copy answers reads.
    pub(super) fn serves(&self) -> bool {
        let at = self.copy.at();
        !self.left.load(Ordering::SeqCst)
            && !self.differs()
            && !self.compares.load(Ordering::SeqCst)
            && self.known.load(Ordering::SeqCst)
            && (at > 0 && at >= self.needs)
            && self.notices.next() > 0
            && self.age_ms() <= UNHEARD_MS
    }

    pub(super) fn at(&self) -> u64 {
        self.copy.at()
    }

    pub(super) fn sessions(&self) -> Result<Vec<String>> {
        self.marked.0.sessions()
    }

    pub(super) fn differs(&self) -> bool {
        self.differs.load(Ordering::SeqCst)
    }

    pub(super) fn says_the_same(&self, same: bool) {
        self.differs.store(!same, Ordering::SeqCst);
    }

    pub(super) fn compares(&self) {
        self.compares.store(true, Ordering::SeqCst);
    }

    /// Reads some pages of the file again. One that became another one ends this
    /// copy, as any damage does.
    pub(super) fn pages(&self, from: u32) -> Result<(bool, Option<u32>)> {
        let found = self.copy.check(from);
        if !matches!(found, Ok((true, _))) {
            self.leave(&anyhow::anyhow!("a page of it changed by itself"));
        }
        found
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
        // Before anything of it is used.
        if message.head.mark != self.marked.1 {
            return Err(Another.into());
        }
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
        // After a comparison nobody knows what was told meanwhile.
        let changed = sent.is_none().then_some(message.head.changed);
        let changed = changed.map(|all| -> Vec<_> {
            let new = all.into_iter().filter(|(_, at)| *at > had);
            new.collect()
        });
        let general = changed.as_ref().map_or(order, |all| {
            let general = all.iter().filter(|(session, _)| session.is_empty());
            general.map(|(_, at)| *at).max().unwrap_or(0)
        });
        let at_ms = now();
        self.store.put(&News {
            order,
            at_ms,
            ledger: self.copy.at(),
            general,
            facts,
        })?;
        self.notices.heard(at_ms);
        self.notices.reached(order, changed);
        Ok(Next::Ask)
    }

    /// What came behind the answer to a change. Without it the line brings it.
    pub(super) async fn with_answer(self: Arc<Self>, bytes: Bytes) {
        let own = self.clone();
        match blocking(move || own.take(&bytes, None)).await {
            Err(e) if lost(&e) => self.leave(&e),
            _ => {}
        }
    }

    async fn step(self: &Arc<Self>, way: &Way, next: Next) -> Result<Next> {
        if next == Next::Pages {
            let (stage, last) = fetched(way, Some(self), &self.directory).await?;
            let own = self.clone();
            // No read between the new pages and the look at them.
            blocking(move || {
                own.known.store(false, Ordering::SeqCst);
                let done = own.copy.finish(stage, &last);
                own.look()?;
                if done.is_ok() {
                    own.compares.store(false, Ordering::SeqCst);
                }
                done
            })
            .await?;
        }
        let mut has = self.has();
        let auth = self.auth.clone();
        has.left = blocking(move || Ok(auth.left()?)).await?;
        let mut names = None;
        if next == Next::Rows {
            let own = self.clone();
            let all = blocking(move || own.store.all(wire::sum)).await?;
            has.rows = Some(wire::sums(all.iter().map(|(_, sum)| *sum)));
            names = Some(all.into_iter().map(|(name, _)| name).collect::<Vec<_>>());
        }
        let bytes = way
            .ask(super::NEXT, serde_json::to_vec(&has)?, PATIENCE)
            .await?;
        let own = self.clone();
        let next = blocking(move || own.take(&bytes, names.as_deref())).await?;
        // Only after that: a message of another ledger ends this copy.
        way.accepted().await;
        Ok(next)
    }

    /// As long as the process lives. The main may be away for any time.
    pub(super) async fn run(self: Arc<Self>, way: Way, mut stop: watch::Receiver<bool>) {
        let (mut next, mut failed) = (Next::Ask, 0);
        let mut folded = clock::Instant::now();
        loop {
            let step = tokio::select! {
                _ = stop.changed() => return,
                () = self.leaves.notified() => {
                    // What is under way gets its answer. Then it begins as a
                    // host without a copy, as another process.
                    clock::sleep(Duration::from_secs(1)).await;
                    std::process::exit(1);
                }
                step = self.step(&way, next) => step,
            };
            // A page whose stream ends asks again, and then the main answers it.
            let shut = way.refused() || !self.serves();
            self.shut
                .send_if_modified(|was| std::mem::replace(was, shut) != shut);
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
                    if lost(&e) {
                        self.leave(&e);
                    }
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
                folded = clock::Instant::now();
                let (own, asks) = (self.clone(), next == Next::Ask);
                let _ = blocking(move || {
                    if asks {
                        Copy::sweep(&own.directory)?;
                    }
                    own.store.fold(now())?;
                    own.copy.fold()
                })
                .await;
            }
            tokio::select! {
                _ = stop.changed() => return,
                () = clock::sleep(pause) => {}
            }
        }
    }
}

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tasks::blocking(work).await?
}
