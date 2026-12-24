//! Replacing or archiving an Agent whose folders are in the library. The steps
//! are those of [`agents`]. The Store asks here itself, so nobody who changes
//! an Agent has to know where the folders are.
use std::{collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, bail};

#[cfg(any(test, feature = "test-support"))]
use super::faults;
use super::{
    Store,
    agents::{self, Answer, Receipt, Request, Step},
    rows::{Command, Reply},
    side::HomeLibrary,
};
use crate::store::agents::replacement::Folders;

/// How long an operation that could not be ended waits for the next attempt.
const RETRY: Duration = Duration::from_secs(5);

/// A change that a user has asked for.
pub struct Change {
    pub owner: String,
    /// That of the replacement.
    pub operation: String,
    pub digest: String,
    pub request: Request,
}

/// Ends what a change has left open, unless it ended well. A caller can go away
/// at any point: then nothing of the change runs any more, except a commit that
/// has begun, and the question for the receipt waits for that.
struct Leftover {
    store: Store,
    home: Arc<HomeLibrary>,
    settled: bool,
}

impl Drop for Leftover {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let (store, home) = (self.store.clone(), self.home.clone());
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return; // The next start ends it.
        };
        runtime.spawn(async move {
            while !home.closed() {
                match store.end_agent_changes(&home).await {
                    Ok(()) => return,
                    Err(error) => tracing::error!(
                        error = format!("{error:#}"),
                        "a change of an Agent still holds the folders"
                    ),
                }
                tokio::time::sleep(RETRY).await;
            }
        });
    }
}

async fn step(home: &HomeLibrary, step: Step) -> Result<Answer> {
    match home.command(Command::Agent(step)).await? {
        Reply::Agent(answer) => Ok(answer),
        other => bail!("the library gave another answer: {other:?}"),
    }
}

impl Store {
    /// Hold the folders, decide the Agent with those that use it, and let the
    /// chosen ones follow.
    ///
    /// `decide` changes the main Store in one transaction, or not at all. It
    /// runs in the task of the caller, whose approval belongs to that task.
    /// `earlier` looks for its receipt: a repeat of an operation that has ended
    /// gets that answer. It runs when no other change is open any more, so of
    /// two equal requests the second one finds the answer of the first.
    ///
    /// Every caller has the folder changes of the Hub stopped, so two of these
    /// never meet with the lock of the automations between them.
    ///
    /// # Errors
    /// `agent_conflict` if the operation ID stands for something else; the
    /// error of `decide`; or that the folders have not followed yet. They then
    /// stay held until that is done.
    pub async fn with_held_folders<T, D, F>(
        &self,
        home: &Arc<HomeLibrary>,
        change: Change,
        earlier: impl Future<Output = Result<Option<T>>> + Send,
        decide: D,
    ) -> Result<T>
    where
        D: FnOnce(Folders) -> F + Send,
        F: Future<Output = Result<T>> + Send,
        T: Send,
    {
        let live = Arc::clone(&home.live).lock_owned().await;
        self.end_left(home).await?;
        if let Some(done) = earlier.await? {
            return Ok(done);
        }
        let agent = change.request.agent().to_owned();
        let hold = Step::Hold {
            owner: change.owner.clone(),
            operation: change.operation.clone(),
            digest: change.digest,
            request: change.request,
        };
        let mut leftover = Leftover {
            store: self.clone(),
            home: Arc::clone(home),
            settled: false,
        };
        // If the caller goes away here, the lock stays until the hold is stored
        // or not. Otherwise it could be stored after somebody has looked.
        let holding = Arc::clone(home);
        let asked = tokio::spawn(async move { (step(&holding, hold).await, live) });
        let (answer, live) = asked.await.context("the hold of the folders stopped")?;
        let folders = match answer? {
            Answer::Held(folders) => folders,
            // Without a receipt it was applied before a restore.
            Answer::Conflict => bail!("agent_conflict"),
            other => bail!("the library gave another answer: {other:?}"),
        };
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the hold")?;
        let decided = decide(folders).await;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the decision")?;
        let ended = self
            .finish_agent_change(home, &change.owner, &change.operation, &agent)
            .await;
        leftover.settled = ended.is_ok();
        drop(live);
        match (decided, ended) {
            (Ok(decided), Ok(())) => Ok(decided),
            (Ok(_), Err(error)) => Err(error.context("the folders have not followed yet")),
            (Err(error), _) => Err(error),
        }
    }

    /// At a start, when the catalog is connected and before anything reads the
    /// folders of an Agent: end what is still held, as the main Store has
    /// decided.
    ///
    /// # Errors
    /// When a decision cannot be read. The folders then stay held, and it is
    /// tried again.
    pub async fn resume_agent_changes(&self) -> Result<()> {
        let Some(home) = self.library_home().await? else {
            return Ok(());
        };
        let mut leftover = Leftover {
            store: self.clone(),
            home: Arc::clone(&home),
            settled: false,
        };
        self.end_agent_changes(&home).await?;
        leftover.settled = true;
        Ok(())
    }

    async fn end_agent_changes(&self, home: &Arc<HomeLibrary>) -> Result<()> {
        let _live = home.live.lock().await;
        self.end_left(home).await
    }

    /// Under `live` nothing in this process decides any more.
    async fn end_left(&self, home: &Arc<HomeLibrary>) -> Result<()> {
        if let Some(held) = home.read(agents::open).await? {
            let agent = held.request.agent();
            self.finish_agent_change(home, &held.owner, &held.operation, agent)
                .await?;
        }
        Ok(())
    }

    async fn finish_agent_change(
        &self,
        home: &HomeLibrary,
        owner: &str,
        operation: &str,
        agent: &str,
    ) -> Result<()> {
        let settled = self.settled_replacement(owner, operation, agent);
        let receipt = settled
            .await
            .context("read what was decided of the Agent")?;
        let finish = Step::Finish {
            owner: owner.into(),
            operation: operation.into(),
            receipt: receipt.map(|(digest, agent)| Receipt { digest, agent }),
        };
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the receipt")?;
        match step(home, finish).await? {
            Answer::Applied | Answer::Released => Ok(()),
            Answer::Conflict => {
                // Another request has this operation ID. The user of that one
                // has the receipt, and `decide` has refused this one.
                tracing::warn!(operation, "a change of an Agent ended without its folders");
                Ok(())
            }
            other => bail!("the library gave another answer: {other:?}"),
        }
    }

    /// Give a folder of an earlier release its Agent, if it names none.
    pub(in crate::store) async fn translate_held_folder(
        &self,
        home: &HomeLibrary,
        owner: &str,
        folder: &str,
        agent: &str,
    ) -> Result<bool> {
        let translate = Step::Translate {
            owner: owner.into(),
            folder: folder.into(),
            agent: agent.into(),
        };
        match step(home, translate).await? {
            Answer::Translated(set) => Ok(set),
            other => bail!("the library gave another answer: {other:?}"),
        }
    }

    /// The folders outside the Trash that use an Agent, without holding them.
    pub(in crate::store) async fn folders_using(
        &self,
        owner: &str,
        agent: &str,
    ) -> Result<Option<Folders>> {
        let Some(home) = self.library_home().await? else {
            return Ok(None);
        };
        let (owner, agent) = (owner.to_owned(), agent.to_owned());
        let using = home.read(move |db| agents::using(db, &owner, &agent, false));
        Ok(Some(using.await?))
    }
}

/// The chosen folders at the revisions that the user has confirmed. The library
/// refuses one that does not use the Agent, unless the operation has a receipt.
pub(in crate::store) fn chosen(ids: &[String], using: &Folders) -> BTreeMap<String, i64> {
    let revision = |id: &String| (id.clone(), using.get(id).copied().unwrap_or(0));
    ids.iter().map(revision).collect()
}
