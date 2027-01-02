//! The choice of a person whether agents may start sessions with an account,
//! taken over from the old service (`agent_initiated_use`). It is looked at
//! when a session is created and again when it gets its place, never in a
//! prompt, and never for a person.
//!
//! The choice lies in the table of the person's layout under a key that no
//! person can have, so that the release before opens the same store. That
//! release does not know the choice and lets agents start as it always did.
use super::{Joined, Principal, Registration, agent_defaults, command, control};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const DENIED: &str = "agent_initiated_use_denied";
/// The owner did not tick this provider for agents.
pub const UNTICKED: &str = "agent_target_not_allowed";
type Refusal = (&'static str, String);
/// More accounts than any configuration has.
const MOST: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Use {
    Allow,
    Deny,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    pub operation: String,
    pub expected_revision: u64,
    pub account: String,
    pub value: Use,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    #[serde(skip)]
    pub revision: u64,
    deny: BTreeSet<String>,
}
impl Choices {
    pub(crate) fn of(&self, account: &str) -> Use {
        if self.deny.contains(account) {
            Use::Deny
        } else {
            Use::Allow
        }
    }
    pub fn denies(&self, account: &str) -> bool {
        self.of(account) == Use::Deny
    }
}

// A subject comes from a header, which cannot hold a line break.
fn key(person: &str) -> String {
    format!("agent-use\n{person}")
}

/// One row by its key. One that cannot be read fails, so nothing starts.
pub(crate) fn read(tx: &Transaction<'_>, person: &str) -> Result<Choices> {
    Ok(stored(tx, person)?.0)
}
fn stored(tx: &Transaction<'_>, person: &str) -> Result<(Choices, String)> {
    let row: Option<(u64, String, String)> = tx
        .query_row(
            "SELECT revision,request,body FROM service_about_layout WHERE owner=?",
            [key(person)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((revision, request, body)) = row else {
        return Ok(Default::default());
    };
    let choices = Choices {
        revision,
        ..serde_json::from_str(&body)?
    };
    Ok((choices, request))
}

/// The new choices, or the code of the old service for the refusal. The same
/// operation again changes nothing.
pub(crate) fn change(
    tx: &Transaction<'_>,
    person: &str,
    edit: &Edit,
) -> Result<Result<Choices, &'static str>> {
    let (mut choices, last) = stored(tx, person)?;
    if crate::id("operation", &edit.operation).is_err() {
        return Ok(Err("invalid_argument"));
    }
    if !last.is_empty() {
        let last: Edit = serde_json::from_str(&last)?;
        if last.operation == edit.operation {
            // A page that was loaded again may name the revision it sees now.
            let same = last.account == edit.account && last.value == edit.value;
            return Ok(if same {
                Ok(choices)
            } else {
                Err("invalid_argument")
            });
        }
    }
    if edit.expected_revision != choices.revision {
        return Ok(Err("revision_conflict"));
    }
    match edit.value {
        Use::Deny => choices.deny.insert(edit.account.clone()),
        Use::Allow => choices.deny.remove(&edit.account),
    };
    ensure!(choices.deny.len() <= MOST, "too many accounts");
    choices.revision += 1;
    tx.execute(
        "INSERT INTO service_about_layout(owner,revision,request,body) VALUES(?,?,?,?)
         ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,request=excluded.request,body=excluded.body",
        (
            key(person),
            choices.revision,
            serde_json::to_string(edit)?,
            serde_json::to_string(&choices)?,
        ),
    )?;
    Ok(Ok(choices))
}

/// What is settled before a session begins.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Answered {
    Nothing,
    /// A call asks for the tick itself, together with its limits.
    Tick,
    /// The owner also allowed the preset of this one call. The write that
    /// accepts the call spends that answer, or nothing begins.
    Preset,
}
fn refused(refusal: Option<Refusal>) -> Result<()> {
    match refusal {
        Some((code, reason)) => Err(control::create::No(code, Some(reason)).into()),
        None => Ok(()),
    }
}
fn unticked(provider: &str) -> String {
    format!("The owner has not ticked \"{provider}\" for agents, so nothing was started")
}

impl Joined {
    /// Whether a call of an agent may go to this provider at all.
    pub(super) fn callable(&self, choices: &Choices, provider: &str) -> bool {
        !self.person_only_account(provider)
            && self.members.values().any(|(name, service)| {
                name == provider && choices.of(&service.account_scope()) == Use::Allow
            })
    }

    /// Refuses a new session on this account that `starter` begins, which is
    /// another session or an automation. A person who starts one is not asked.
    pub(super) fn may_start(&self, starter: &Principal) -> Result<()> {
        refused(self.db.read_with(|tx| self.refuses(tx, starter))?)
    }

    /// The same, and whether the owner ticked the provider for the starter and
    /// its model and effort are not for a person alone. A call asks for the tick itself,
    /// together with its limits.
    pub(super) fn may_begin(
        &self,
        starter: &Principal,
        c: &crate::generated::Create,
        fork: Option<&crate::generated::Fork>,
        call: Answered,
    ) -> Result<()> {
        let beginning = Beginning::New(c, fork);
        refused(
            self.db
                .read_with(|tx| self.refuses_session(tx, starter, &c.provider, &beginning, call))?,
        )
    }

    pub(super) fn begins(tx: &Transaction<'_>, caller: &str) -> Result<agent_defaults::Begins> {
        let person = super::purge::person_of(tx, caller)?;
        let own = Self::registration_in(tx, caller)?.map(|reg| reg.provider);
        agent_defaults::Begins::read(
            tx,
            person.as_deref(),
            own.as_deref().unwrap_or_default(),
            caller,
        )
    }

    fn refuses_session(
        &self,
        tx: &Transaction<'_>,
        starter: &Principal,
        provider: &str,
        beginning: &Beginning<'_>,
        call: Answered,
    ) -> Result<Option<Refusal>> {
        if let Some(refusal) = self.refuses(tx, starter)? {
            return Ok(Some(refusal));
        }
        let Principal::Agent(caller) = starter else {
            return Ok(None);
        };
        if call == Answered::Nothing && !Self::begins(tx, caller)?.with(provider) {
            return Ok(Some((UNTICKED, unticked(provider))));
        }
        if call == Answered::Preset {
            return Ok(None);
        }
        let owner = super::purge::person_of(tx, caller)?;
        let code = beginning.for_a_person(tx, owner.as_deref(), provider)?;
        Ok(code.map(|code| (code, model::reason(code).unwrap_or(code).into())))
    }

    /// Two rows by their keys and the short walk from a child to its person.
    fn refuses(&self, tx: &Transaction<'_>, starter: &Principal) -> Result<Option<Refusal>> {
        let person = match starter {
            Principal::Agent(session) => super::purge::person_of(tx, session)?,
            other => other.manager().map(str::to_owned),
        };
        // Nobody but a person has made a choice.
        let Some(person) = person else {
            return Ok(None);
        };
        let account = self.account_scope();
        let denied = read(tx, &person)?.denies(&account);
        Ok(denied.then(|| (DENIED, Self::only_owner(&account))))
    }
    fn only_owner(account: &str) -> String {
        format!("Account \"{account}\" is owner-started only")
    }

    /// The stored proof of a start that was not made is a code.
    pub(super) fn readable_proof(&self, proof: String) -> String {
        if proof == DENIED {
            Self::only_owner(&self.account_scope())
        } else if proof == UNTICKED {
            "The owner has not ticked this provider for agents".into()
        } else if let Some(reason) = model::reason(&proof) {
            reason.into()
        } else {
            proof
        }
    }

    /// The same question again when a waiting session gets its place, as the
    /// old service asked before it registered a child. Only the first worker
    /// of a session that a session or an automation made is asked about. What
    /// runs already goes on, and a person may always start it.
    pub(super) fn refuses_first_start(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        reg: &Registration,
    ) -> Result<Option<Refusal>> {
        if tx
            .prepare("SELECT 1 FROM service_past_workers WHERE session=? LIMIT 1")?
            .exists([session])?
        {
            return Ok(None);
        }
        let by: Vec<u8> = tx.query_row(
            "SELECT principal FROM service_ops WHERE session=? AND id=?",
            (session, command(&reg.creation)),
            |r| r.get(0),
        )?;
        let starter: Principal = serde_json::from_slice(&by)?;
        if starter.signed_in() {
            return Ok(None);
        }
        let waiting = Beginning::Stored(session);
        self.refuses_session(tx, &starter, &reg.provider, &waiting, Answered::Nothing)
    }
}

#[cfg(test)]
mod begins;
mod model;
use model::Beginning;
pub(super) use model::persons_choice;
#[cfg(test)]
mod tests {
    use super::*;
    use ledger::Journal;

    #[test]
    fn a_choice_is_kept_per_person_and_beside_the_layout() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = Journal::create(&root.path().join("ledger"), &root.path().join("witness"))?;
        Joined::install_events(&db)?;
        let save = |operation: &str, expected_revision, value| {
            db.write_with(|tx| {
                let edit = Edit {
                    operation: operation.into(),
                    expected_revision,
                    account: "primary".into(),
                    value,
                };
                Ok(change(tx, "one", &edit)?.map(|c| c.revision))
            })
        };
        let of = |person: &str, account: &str| {
            db.read_with(|tx| Ok(read(tx, person)?.of(account) == Use::Deny))
        };
        assert!(!of("one", "primary")?);
        assert_eq!(save("a", 0, Use::Deny)?, Ok(1));
        // The answer was lost: the same operation again.
        assert_eq!(save("a", 0, Use::Deny)?, Ok(1));
        assert_eq!(save("a", 1, Use::Deny)?, Ok(1));
        assert_eq!(save("a", 0, Use::Allow)?, Err("invalid_argument"));
        assert_eq!(save("b", 0, Use::Allow)?, Err("revision_conflict"));
        assert!(of("one", "primary")?);
        assert!(!of("one", "second")? && !of("two", "primary")?);
        assert_eq!(save("b", 1, Use::Allow)?, Ok(2));
        assert!(!of("one", "primary")?);
        let layouts: u64 = db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT count(*) FROM service_about_layout WHERE owner IN ('one','two')",
                [],
                |r| r.get(0),
            )?)
        })?;
        assert_eq!(layouts, 0);
        Ok(())
    }
}
