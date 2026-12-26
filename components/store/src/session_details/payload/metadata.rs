//! No writes here. A proposal is indivisible and retains its compare inputs.
use super::{BTreeMap, BTreeSet, Fields, Identity, Result, SETTINGS, Value, ensure};

#[derive(Clone, PartialEq)]
pub(super) struct Entry {
    pub revision: u64,
    pub explicit: Option<Value>,
    pub inherited: Option<Value>,
}

impl Entry {
    pub fn effective(&self) -> Option<&Value> {
        self.explicit.as_ref().or(self.inherited.as_ref())
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Retained(pub BTreeMap<&'static str, Entry>);

impl Retained {
    pub fn validate(&self, stored: &Fields) -> Result<()> {
        ensure!(
            self.0.len() == SETTINGS.len() && stored.keys().all(|k| SETTINGS.contains(k)),
            "unclassified detail"
        );
        for &prefix in SETTINGS {
            ensure!(
                self.0
                    .get(prefix)
                    .is_some_and(|entry| entry.explicit.as_ref() == stored.get(prefix)),
                "missing or inconsistent detail {prefix}"
            );
        }
        Ok(())
    }

    pub fn replace(
        &self,
        prefix: &'static str,
        observed: &Entry,
        next: Option<Value>,
    ) -> Result<Self> {
        ensure!(
            SETTINGS.contains(&prefix) && self.0.get(prefix) == Some(observed),
            "stale detail"
        );
        let mut result = self.clone();
        let revision = observed
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("revision exhausted"))?;
        result.0.insert(
            prefix,
            Entry {
                revision,
                explicit: next,
                inherited: observed.inherited.clone(),
            },
        );
        Ok(result)
    }

    pub fn explicit(&self) -> Fields {
        self.0
            .iter()
            .filter_map(|(&name, entry)| Some((name, entry.explicit.clone()?)))
            .collect()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Revisions {
    pub actor: u64,
    pub details: u64,
    pub binding: i64,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct DraftReceipt {
    pub operation: String,
    pub draft_revision: u64,
}

pub(super) struct Checked {
    pub identity: Identity,
    pub revisions: Revisions,
    pub draft_revision: Option<u64>,
    pub committed: Option<DraftReceipt>,
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct ActorChange {
    pub title: Option<String>,
    pub preferences: Option<Value>,
    pub clear_draft: Option<DraftReceipt>,
}

// The outer Option indicates presence in the patch. JSON null is an explicit edit.
#[derive(Clone, Default, PartialEq)]
pub(super) struct DetailChange {
    pub workspace: Option<[Value; 3]>,
    pub review: Option<Value>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Request {
    pub identity: Identity,
    pub operation: String,
    pub observed: Revisions,
    pub actor: ActorChange,
    pub details: DetailChange,
    pub cwd: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Refused {
    Duplicate,
    Unavailable,
    WrongScope,
    Invalid,
    StaleActor,
    StaleBinding,
    StaleDetails,
    UnprovedClear,
}

impl Checked {
    fn check(&self, request: &Request) -> std::result::Result<(), Refused> {
        if !self.identity.complete() || self.identity != request.identity {
            return Err(Refused::WrongScope);
        }
        let actor = request.actor != ActorChange::default();
        let details = request.details != DetailChange::default();
        let binding = request.cwd.is_some();
        if request.operation.is_empty()
            || !(actor || details || binding)
            || request.cwd.as_ref().is_some_and(String::is_empty)
        {
            return Err(Refused::Invalid);
        }
        if actor && self.revisions.actor != request.observed.actor {
            return Err(Refused::StaleActor);
        }
        if binding && self.revisions.binding != request.observed.binding {
            return Err(Refused::StaleBinding);
        }
        if details && self.revisions.details != request.observed.details {
            return Err(Refused::StaleDetails);
        }
        if let Some(clear) = &request.actor.clear_draft
            && (clear.operation != request.operation
                || Some(clear.draft_revision) != self.draft_revision
                || Some(clear) != self.committed.as_ref())
        {
            return Err(Refused::UnprovedClear);
        }
        Ok(())
    }
}

// There is deliberately no patch for library, Trash, queues, status or ingest
// reports. The caller applies all lanes of a successful request together.
pub(super) fn batch(
    current: &BTreeMap<String, Checked>,
    requests: Vec<Request>,
) -> Vec<(String, std::result::Result<Request, Refused>)> {
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for request in &requests {
        let id = &request.identity.session;
        if !seen.insert(id) {
            duplicates.insert(id.clone());
        }
    }
    requests
        .into_iter()
        .map(|request| {
            let id = request.identity.session.clone();
            let outcome = if duplicates.contains(&id) {
                Err(Refused::Duplicate)
            } else {
                current
                    .get(&id)
                    .ok_or(Refused::Unavailable)
                    .and_then(|now| now.check(&request))
                    .map(|()| request)
            };
            (id, outcome)
        })
        .collect()
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Origin {
    New,
    Continue(Identity),
    Fork(Identity),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Creation {
    pub destination: Identity,
    pub origin: Origin,
    pub operation: String,
    pub provider: String,
    pub input: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Hub,
    RegisterMain,
    // A prior decision is evidence only. It never schedules an effect.
    Recorded,
}

pub(super) enum History<'a> {
    Pristine,
    Open,
    Committed(&'a Creation),
    Uncertain,
}

impl Identity {
    fn complete(&self) -> bool {
        !self.session.is_empty() && !self.owner.is_empty()
    }
}

impl Creation {
    pub fn plan(&self, scope: &Identity, history: History<'_>) -> Result<Route> {
        ensure!(
            scope.complete() && scope == &self.destination,
            "wrong creation scope"
        );
        ensure!(
            !self.operation.is_empty() && !self.provider.is_empty() && !self.input.is_empty(),
            "incomplete creation"
        );
        if let Origin::Continue(parent) | Origin::Fork(parent) = &self.origin {
            ensure!(
                parent.complete() && parent.owner == scope.owner && parent.session != scope.session,
                "wrong parent scope"
            );
        }
        match history {
            History::Committed(original) => {
                ensure!(self == original, "operation changed");
                Ok(Route::Recorded)
            }
            History::Open | History::Uncertain => anyhow::bail!("unresolved destination"),
            History::Pristine if self.provider == "claude-code" => Ok(Route::Hub),
            History::Pristine => Ok(Route::RegisterMain),
        }
    }
}
