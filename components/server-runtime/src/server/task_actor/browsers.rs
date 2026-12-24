//! A standalone browser. The host drives it on its Machine under the lifecycle
//! lock, as it does today, and says here what it is about to do and what the
//! Machine confirmed. An unfinished deletion or Clear data request stays in the
//! row with its ID, so repeating it on the Machine is the same request.
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Decided, Reply};
use crate::actor_ledger::Connection;
use crate::actor_runtime::Decision;
use crate::store::{
    standalone_browsers::{MAX_BROWSERS, NewBrowser, Update, row_value},
    tasks::{
        TaskTables,
        browsers::{self as rows, Browser, Receipt},
    },
};

/// A change that the owner asked for. The same request gets the same answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub operation: String,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Nobody else finds the browser.
    pub owner: String,
    pub change: Change,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Create {
        request: Request,
        label: String,
        machine: String,
        instance: String,
        start_url: Option<String>,
        folder: Option<String>,
        position: i64,
    },
    /// What is left out stays.
    Update {
        request: Request,
        revision: u64,
        label: Option<String>,
        folder: Option<Folder>,
        position: Option<i64>,
    },
    /// Begin to delete it. It goes away once the Machine has confirmed.
    Delete {
        request: Request,
        revision: u64,
    },
    /// The Machine has confirmed this deletion.
    Deleted {
        revoke_operation: String,
    },
    /// Begin to clear its data.
    Reset {
        request: String,
        profile_revision: u64,
    },
    /// The Machine has answered this request.
    ResetSettled {
        request: String,
        profile_revision: Option<u64>,
    },
    Profile {
        revision: u64,
    },
    /// The one visit of its start page. Only the first one may go there.
    ClaimStart,
}

/// None is the top level.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", content = "value", rename_all = "snake_case")]
pub enum Answer {
    /// Done now, or by the same request before.
    Done(Value),
    Refused(String),
    /// It has another revision than the owner knew.
    Conflict(Box<Browser>),
    /// Whether this was the first.
    Claimed(bool),
    /// The browser with the request that is pending.
    Pending(Box<Browser>),
}

pub struct Facts {
    browser: Option<Browser>,
    receipt: Option<Receipt>,
    count: usize,
}

impl Change {
    const fn request(&self) -> Option<&Request> {
        match self {
            Self::Create { request, .. }
            | Self::Update { request, .. }
            | Self::Delete { request, .. } => Some(request),
            _ => None,
        }
    }
}

pub(super) fn facts(
    db: &Connection,
    id: &str,
    now_ms: i64,
    Command { owner, change }: &Command,
) -> Result<Facts> {
    let receipt = |request: &Request| rows::receipt(db, owner, &request.operation, now_ms);
    Ok(Facts {
        browser: rows::one(db, owner, id)?,
        receipt: change.request().map(receipt).transpose()?.flatten(),
        count: rows::count(db, owner)?,
    })
}

fn answer(answer: Answer) -> Decided {
    Decision::keep(Reply::Browser(answer))
}

fn refused(code: &str) -> Decided {
    answer(Answer::Refused(code.into()))
}

pub(super) fn apply(
    id: &str,
    now_ms: i64,
    Command { owner, change }: Command,
    facts: Facts,
) -> Result<Decided> {
    if let Some((request, receipt)) = change.request().zip(facts.receipt) {
        return Ok(if receipt.request_hash == request.hash {
            answer(Answer::Done(serde_json::from_str(&receipt.result)?))
        } else {
            refused("operation_reused")
        });
    }
    let request = change.request().cloned();
    let Some(browser) = facts.browser else {
        return match (create(id, now_ms, change), request) {
            (Some(_), _) if facts.count >= MAX_BROWSERS => Ok(refused("browser_limit")),
            (Some(browser), Some(request)) => done(owner, request, browser, true, now_ms),
            _ => Ok(refused("browser_not_found")),
        };
    };
    if let Some(request) = request {
        return requested(owner, request, browser, change, now_ms);
    }
    confirmed(owner, browser, change, now_ms)
}

fn create(id: &str, now_ms: i64, change: Change) -> Option<Browser> {
    let Change::Create {
        label,
        machine,
        instance,
        start_url,
        folder,
        position,
        ..
    } = change
    else {
        return None;
    };
    let new = NewBrowser {
        browser_id: id.into(),
        label,
        machine_id: machine,
        instance_id: instance,
        start_url,
        folder_id: folder,
        position,
    };
    Some(new.row(now_ms))
}

/// The owner changes a browser as it was last seen.
fn requested(
    owner: String,
    request: Request,
    mut browser: Browser,
    change: Change,
    now_ms: i64,
) -> Result<Decided> {
    let (Change::Update { revision, .. } | Change::Delete { revision, .. }) = &change else {
        bail!("there is a browser with this ID");
    };
    if browser.revision != *revision {
        return Ok(answer(Answer::Conflict(Box::new(browser))));
    }
    if let Change::Update {
        label,
        folder,
        position,
        ..
    } = change
    {
        let update = Update {
            label,
            folder_id: folder.map(|folder| folder.id),
            position,
        };
        if let Err(code) = browser.change(&update) {
            return Ok(refused(code));
        }
    } else {
        browser.begin_delete(&owner, now_ms);
    }
    browser.revision = browser.revision.saturating_add(1);
    done(owner, request, browser, false, now_ms)
}

fn done(
    owner: String,
    request: Request,
    browser: Browser,
    new: bool,
    now_ms: i64,
) -> Result<Decided> {
    let result = row_value(&browser);
    let receipt = Receipt {
        owner: owner.clone(),
        operation: request.operation,
        request_hash: request.hash,
        result: serde_json::to_string(&result)?,
        created_ms: now_ms,
    };
    let mut out = answer(Answer::Done(result));
    out.rows = Some(Box::new(move |home, _| {
        home.core::<TaskTables, _>(|tx| {
            if new {
                rows::create(tx, &owner, &browser)?;
            } else {
                rows::update(tx, &owner, &browser)?;
            }
            rows::answered(tx, &receipt)
        })
    }));
    Ok(out)
}

/// The host is about to ask the Machine, or has its answer.
fn confirmed(owner: String, before: Browser, change: Change, now_ms: i64) -> Result<Decided> {
    let mut browser = before.clone();
    let reply = match change {
        Change::Deleted { revoke_operation } => {
            let this = browser.revoke_operation_id == Some(revoke_operation);
            let mut out = answer(Answer::Claimed(this));
            if this {
                let id = browser.browser_id;
                out.rows = Some(Box::new(move |home, _| {
                    home.core::<TaskTables, _>(|tx| rows::remove(tx, &owner, &id))
                }));
            }
            return Ok(out);
        }
        Change::Reset {
            request,
            profile_revision,
        } => {
            if browser.deleting() {
                return Ok(refused("browser_deleting"));
            }
            match &browser.pending_reset_request_id {
                None => {
                    browser.pending_reset_request_id = Some(request);
                    browser.pending_reset_expected_revision = Some(profile_revision);
                }
                Some(pending) if *pending == request => {}
                Some(_) => return Ok(refused("browser_busy")),
            }
            Answer::Pending(Box::new(browser.clone()))
        }
        Change::ResetSettled {
            request,
            profile_revision,
        } => {
            let this = browser.pending_reset_request_id == Some(request);
            if this {
                browser.pending_reset_request_id = None;
                browser.pending_reset_expected_revision = None;
                browser.profile_revision = profile_revision.unwrap_or(browser.profile_revision);
            }
            Answer::Claimed(this)
        }
        Change::Profile { revision } => {
            browser.profile_revision = revision;
            Answer::Claimed(true)
        }
        Change::ClaimStart => {
            let first = browser.start_url.is_some()
                && browser.start_navigation_ms.is_none()
                && !browser.deleting();
            if first {
                browser.start_navigation_ms = Some(now_ms);
            }
            Answer::Claimed(first)
        }
        Change::Create { .. } | Change::Update { .. } | Change::Delete { .. } => {
            bail!("a request without its operation")
        }
    };
    let mut out = answer(reply);
    if browser != before {
        out.rows = Some(Box::new(move |home, _| {
            home.core::<TaskTables, _>(|tx| rows::update(tx, &owner, &browser))
        }));
    }
    Ok(out)
}
