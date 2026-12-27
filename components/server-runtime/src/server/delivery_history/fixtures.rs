//! In-memory examples for contract consumers. No storage or dispatch.
use super::*;
use crate::matrix_session_rules::proof::Known;

#[derive(Clone, Copy)]
pub enum Admission {
    Main(u64),
    Home(u64),
}

pub struct Snapshot {
    pub scope: Scope,
    pub rows: Vec<(Key, Admission, Record)>,
}

impl History<Key, Record> for Snapshot {
    fn scan(
        &self,
        scope: &Scope,
        cutoff: Revision,
        after: Option<&Key>,
        count: usize,
    ) -> Result<Vec<(Key, Record)>, ReadError> {
        if scope != &self.scope {
            return Err(ReadError::Unavailable);
        }
        Ok(self
            .rows
            .iter()
            .filter(|(key, at, _)| {
                after.is_none_or(|a| key > a)
                    && match at {
                        Admission::Main(n) => *n <= cutoff.main,
                        Admission::Home(n) => *n <= cutoff.home,
                    }
            })
            .take(count)
            .map(|(k, _, row)| (k.clone(), row.clone()))
            .collect())
    }
}

#[must_use]
pub fn snapshot() -> Snapshot {
    let receipt = example::receipt();
    let item = receipt.item;
    let entry = Entry {
        accepted_ms: 42,
        source: receipt.input.source,
        message_id: receipt.input.message_id,
        target: receipt.input.target,
        item: item.clone(),
        operation: Some(receipt.operation),
        producer: receipt.input.producer,
        wording: Wording::Original(receipt.input.body),
        view: View::Checking,
        reason: "Waiting for evidence".into(),
        revision: receipt.accepted_revision,
        due_ms: None,
        charged: 0,
        evidence: vec![],
        related: vec![],
        transcript: None,
    };
    Snapshot {
        scope: Scope {
            owner: receipt.owner.clone(),
            reader: Reader::Person {
                id: receipt.owner.clone(),
                can_copy: true,
            },
            generation: Generation {
                authority: 2,
                main_restore: 0,
                home_restore: 0,
            },
            revision: Revision { main: 7, home: 3 },
            session: None,
            notices_only: false,
        },
        rows: vec![(
            Key {
                accepted_ms: 42,
                item,
            },
            Admission::Main(7),
            Record {
                owner: receipt.owner,
                personal_draft: None,
                entry: Some(entry),
            },
        )],
    }
}

#[must_use]
pub fn attempt() -> Attempt {
    Attempt {
        item: example::receipt().item,
        number: 1,
        command_id: "command1".into(),
        effect_id: "effect1".into(),
        owner_generation: 2,
        actor_epoch: 3,
        target: Target {
            machine: "m1".into(),
            worker: "w1".into(),
            epoch: 4,
            turn: Some("t1".into()),
        },
    }
}

/// One operation and one possible handoff. Tests supply the owner's facts.
pub struct Fake {
    pub scope: Scope,
    pub receipt: Option<Receipt>,
    pub current: Option<Attempt>,
    pub known: Known,
    pub reports: Vec<Report>,
    pub revision: u64,
    pub charged: u32,
    pub parked: Option<Park>,
    pub stopped: Option<ExactStop>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            scope: snapshot().scope,
            receipt: None,
            current: None,
            known: Known {
                written: false,
                settled: false,
                used: false,
            },
            reports: vec![],
            revision: 0,
            charged: 0,
            parked: None,
            stopped: None,
        }
    }
}

impl OwnerTransaction for Fake {
    fn capabilities_at(&self, scope: &Scope) -> Result<Capabilities, Denial> {
        if scope != &self.scope {
            return Err(Denial::StaleOwner);
        }
        Ok(Capabilities {
            scope: scope.clone(),
            per_machine_revocation_live: false,
            bindings: vec![],
            producers: vec![],
            exact_stop: false,
            recovery_ready: false,
        })
    }

    fn record_acceptance(&mut self, receipt: Receipt) -> Result<Acceptance, Denial> {
        if receipt.owner != self.scope.owner {
            return Err(Denial::Unauthorized);
        }
        if let Some(old) = &self.receipt {
            if old.operation != receipt.operation
                || old.item.session != receipt.item.session
                || old.item.incarnation != receipt.item.incarnation
            {
                return Err(Denial::ChangedInput);
            }
            return Ok(Acceptance::Repeated(old.replay(&receipt.input)?.clone()));
        }
        self.revision = receipt.accepted_revision;
        self.receipt = Some(receipt.clone());
        Ok(Acceptance::New(receipt))
    }

    fn record_attempt(&mut self, attempt: Attempt) -> Result<(), Denial> {
        if self.current.is_some()
            || self.parked.is_some()
            || self.receipt.as_ref().is_none_or(|r| r.item != attempt.item)
            || attempt.owner_generation != self.scope.generation.authority
        {
            return Err(Denial::InexactTarget);
        }
        self.revision += 1;
        self.current = Some(attempt);
        Ok(())
    }

    fn record_evidence(&mut self, report: Report) -> Result<Proof, Denial> {
        let current = self.current.as_ref().ok_or(Denial::InexactTarget)?;
        let proof = current.assess(&report, self.known);
        if proof == Proof::Elsewhere {
            return Err(Denial::InexactTarget);
        }
        self.revision += 1;
        self.charged += u32::from(proof.costs_a_try());
        self.known.settled |= proof.permits_another();
        self.known.used |= matches!(
            report.observation,
            Observation::Acknowledged | Observation::FullEcho
        );
        self.reports.push(report);
        Ok(proof)
    }

    fn park(&mut self, disposition: Park) -> Result<(), Denial> {
        if self
            .receipt
            .as_ref()
            .is_none_or(|r| r.item != disposition.item)
        {
            return Err(Denial::StaleRevision);
        }
        if disposition.expected_revision != self.revision || disposition.charged < self.charged {
            return Err(Denial::StaleRevision);
        }
        self.revision += 1;
        self.charged = disposition.charged;
        self.parked = Some(disposition);
        Ok(())
    }

    fn stop(&mut self, target: &ExactStop) -> Result<(), Denial> {
        if self.current.as_ref().is_none_or(|a| !target.matches(a)) {
            return Err(Denial::InexactTarget);
        }
        self.revision += 1;
        self.stopped = Some(target.clone());
        Ok(())
    }

    fn retire_body(&mut self, item: &Item, _: Retirement) -> Result<(), Denial> {
        if self.receipt.as_ref().is_none_or(|r| &r.item != item) {
            return Err(Denial::StaleRevision);
        }
        if !self.known.settled {
            return Err(Denial::Held);
        }
        // This fake has no authority to verify removal or release pins.
        Err(Denial::Closed)
    }
}
