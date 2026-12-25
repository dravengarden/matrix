//! What the host says about commands and browsers that are in the Home ledger.
use anyhow::{Result, bail};

use super::{
    TaskTables,
    steps::{Answer, Change, Command, Folder, Request, Step},
};
use crate::store::{
    Store,
    background_commands::BackgroundCommandRecord as Record,
    standalone_browsers::{Mutated, NewBrowser, StandaloneBrowser, Update},
};

/// Every refusal of a change, as the main Store names it.
const REFUSALS: [&str; 5] = [
    "browser_limit",
    "browser_not_found",
    "browser_deleting",
    "browser_busy",
    "operation_reused",
];

fn refusal(code: &str) -> Result<&'static str> {
    let known = REFUSALS.into_iter().find(|known| *known == code);
    known.ok_or_else(|| anyhow::anyhow!("refused: {code}"))
}

fn mutated(answer: Answer) -> Result<Mutated> {
    Ok(match answer {
        Answer::Done(value) => Mutated::Done(value),
        Answer::Refused(code) => Mutated::Refused(refusal(&code)?),
        Answer::Conflict(browser) => Mutated::Conflict(*browser),
        other => bail!("the browser answered {other:?}"),
    })
}

fn request((operation, hash): (&str, &str)) -> Request {
    Request {
        operation: operation.into(),
        hash: hash.into(),
    }
}

impl Store {
    async fn tasks_moved(&self) -> Result<bool> {
        Ok(self.stay::<TaskTables>().await?.home().is_some())
    }

    /// `None`: the commands are in the main Store. Otherwise as
    /// [`super::TaskCommands::step`] says.
    pub(in crate::store) async fn moved_command(
        &self,
        command: &str,
        step: Step,
    ) -> Result<Option<Option<(Record, bool)>>> {
        if !self.tasks_moved().await? {
            return Ok(None);
        }
        let actors = self.moved.task_commands.get()?;
        actors.step(command, step).await.map(Some)
    }

    async fn moved_browser(
        &self,
        owner: &str,
        browser: &str,
        change: Change,
    ) -> Result<Option<Answer>> {
        if !self.tasks_moved().await? {
            return Ok(None);
        }
        let actors = self.moved.task_commands.get()?;
        let owner = owner.into();
        actors
            .browser(browser, Command { owner, change })
            .await
            .map(Some)
    }

    pub(in crate::store) async fn create_moved_browser(
        &self,
        owner: &str,
        operation: (&str, &str),
        new: &NewBrowser,
    ) -> Result<Option<Mutated>> {
        let change = Change::Create {
            request: request(operation),
            label: new.label.clone(),
            machine: new.machine_id.clone(),
            instance: new.instance_id.clone(),
            start_url: new.start_url.clone(),
            folder: new.folder_id.clone(),
            position: new.position,
        };
        let answer = self.moved_browser(owner, &new.browser_id, change).await?;
        answer.map(mutated).transpose()
    }

    pub(in crate::store) async fn update_moved_browser(
        &self,
        owner: &str,
        operation: (&str, &str),
        (browser, revision): (&str, u64),
        update: &Update,
    ) -> Result<Option<Mutated>> {
        let change = Change::Update {
            request: request(operation),
            revision,
            label: update.label.clone(),
            folder: update.folder_id.clone().map(|id| Folder { id }),
            position: update.position,
        };
        let answer = self.moved_browser(owner, browser, change).await?;
        answer.map(mutated).transpose()
    }

    pub(in crate::store) async fn delete_moved_browser(
        &self,
        owner: &str,
        operation: (&str, &str),
        (browser, revision): (&str, u64),
    ) -> Result<Option<Mutated>> {
        let request = request(operation);
        let change = Change::Delete { request, revision };
        let answer = self.moved_browser(owner, browser, change).await?;
        answer.map(mutated).transpose()
    }

    /// What the host did or heard. True if it was the first, or this request.
    pub(in crate::store) async fn told_moved_browser(
        &self,
        owner: &str,
        browser: &str,
        change: Change,
    ) -> Result<Option<bool>> {
        let answer = self.moved_browser(owner, browser, change).await?;
        Ok(match answer {
            None => None,
            Some(Answer::Claimed(claimed)) => Some(claimed),
            // The main Store changes no row then either.
            Some(Answer::Refused(code)) if code == "browser_not_found" => Some(false),
            Some(other) => bail!("the browser answered {other:?}"),
        })
    }

    pub(in crate::store) async fn reset_moved_browser(
        &self,
        owner: &str,
        browser: &str,
        (request, profile_revision): (&str, u64),
    ) -> Result<Option<Result<StandaloneBrowser, &'static str>>> {
        let change = Change::Reset {
            request: request.into(),
            profile_revision,
        };
        let answer = self.moved_browser(owner, browser, change).await?;
        Ok(match answer {
            None => None,
            Some(Answer::Pending(browser)) => Some(Ok(*browser)),
            Some(Answer::Refused(code)) => Some(Err(refusal(&code)?)),
            Some(other) => bail!("the browser answered {other:?}"),
        })
    }
}
