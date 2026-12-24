//! Replacing or archiving an Agent whose folders are in the library. Nothing
//! calls it yet. The steps are those of [`agents`](crate::store::library::agents).
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use tokio::sync::Mutex;

#[cfg(test)]
use crate::store::preferences::faults;
use crate::{
    actor_ledger::Ledger,
    store::{
        Store,
        agents::replacement::Folders,
        library::{
            LibraryCommands,
            agents::{self, Answer, Receipt, Request, Step},
            rows::{Command, Reply},
        },
    },
};

/// There is one for each Home. From the hold until the end each change keeps
/// `live`, so a sweep never ends one whose Agent this process still decides.
#[derive(Clone)]
pub struct AgentFolders {
    library: Arc<dyn LibraryCommands>,
    store: Store,
    ledger: Ledger,
    live: Arc<Mutex<()>>,
}

/// A change that a user has asked for.
pub struct Change {
    pub owner: String,
    /// That of the replacement.
    pub operation: String,
    pub digest: String,
    pub request: Request,
}

impl AgentFolders {
    #[must_use]
    pub fn new(library: Arc<dyn LibraryCommands>, store: Store, ledger: Ledger) -> Self {
        Self {
            library,
            store,
            ledger,
            live: Arc::default(),
        }
    }

    /// Hold the folders, decide the Agent with those that use it, and let the
    /// chosen ones follow. The caller can go away meanwhile: this still ends.
    ///
    /// `decide` changes the main Store in one transaction, or not at all.
    /// `earlier` looks for its receipt: a repeat of an operation that has ended
    /// gets that answer. It runs when no other change is open any more, so of
    /// two equal requests the second one finds the answer of the first.
    ///
    /// # Errors
    /// `agent_conflict` if the operation ID stands for something else; the
    /// error of `decide`; or that the folders have not followed yet. The hold
    /// then stays for [`Self::resume`].
    pub async fn run<T, E, D, F>(&self, change: Change, earlier: E, decide: D) -> Result<T>
    where
        T: Send + 'static,
        E: Future<Output = Result<Option<T>>> + Send + 'static,
        D: FnOnce(Folders) -> F + Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let this = self.clone();
        let running = async move {
            let live = this.live.clone().lock_owned().await;
            this.end_left().await?;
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
            let folders = match this.step(hold).await? {
                Answer::Held(folders) => folders,
                // Without a receipt it was applied before a restore.
                Answer::Conflict => bail!("agent_conflict"),
                other => bail!("the library gave another answer: {other:?}"),
            };
            #[cfg(test)]
            faults::hit("after the hold")?;
            let decided = decide(folders).await;
            #[cfg(test)]
            faults::hit("after the decision")?;
            let ended = this.finish(&change.owner, &change.operation, &agent).await;
            drop(live);
            match (decided, ended) {
                (Ok(decided), Ok(())) => Ok(decided),
                (Ok(_), Err(error)) => Err(error.context("the folders have not followed yet")),
                (Err(error), Ok(())) => Err(error),
                (Err(error), Err(open)) => {
                    tracing::error!(
                        error = format!("{open:#}"),
                        "a change of an Agent still holds the folders"
                    );
                    Err(error)
                }
            }
        };
        tokio::spawn(running)
            .await
            .context("the change of the Agent stopped")?
    }

    /// At a start, when the catalog is connected and before anything reads the
    /// folders of an Agent, and from time to time: end what is still held, as the main Store has decided.
    ///
    /// # Errors
    /// When a decision cannot be read. The folders then stay held.
    pub async fn resume(&self) -> Result<()> {
        let this = self.clone();
        let ending = async move {
            let _live = this.live.lock().await;
            this.end_left().await
        };
        tokio::spawn(ending)
            .await
            .context("the change of an Agent stopped")?
    }

    /// Under `live` nothing in this process decides any more.
    async fn end_left(&self) -> Result<()> {
        if let Some(held) = self.ledger.read(agents::open)? {
            let agent = held.request.agent();
            self.finish(&held.owner, &held.operation, agent).await?;
        }
        Ok(())
    }

    /// Give a folder of an earlier release its Agent, if it names none.
    ///
    /// # Errors
    /// When there is no such folder, or something holds the folders.
    pub async fn translate(&self, owner: &str, folder: &str, agent: &str) -> Result<bool> {
        let step = Step::Translate {
            owner: owner.into(),
            folder: folder.into(),
            agent: agent.into(),
        };
        match self.step(step).await? {
            Answer::Translated(set) => Ok(set),
            other => bail!("the library gave another answer: {other:?}"),
        }
    }

    async fn finish(&self, owner: &str, operation: &str, agent: &str) -> Result<()> {
        let settled = self.store.settled_replacement(owner, operation, agent);
        let receipt = settled
            .await
            .context("read what was decided of the Agent")?;
        let step = Step::Finish {
            owner: owner.into(),
            operation: operation.into(),
            receipt: receipt.map(|(digest, agent)| Receipt { digest, agent }),
        };
        #[cfg(test)]
        faults::hit("after the receipt")?;
        match self.step(step).await? {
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

    async fn step(&self, step: Step) -> Result<Answer> {
        match self.library.command(Command::Agent(step)).await? {
            Reply::Agent(answer) => Ok(answer),
            other => bail!("the library gave another answer: {other:?}"),
        }
    }
}
