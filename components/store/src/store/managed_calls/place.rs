//! Every question and change about calls, asked where the calls are: in the main
//! Store, or in the Home ledger. One place has all of them, never both.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Context as _, Result, ensure};

use super::{
    Leased, Record, Request, Store,
    approvals::steps::{Command, Reply},
    ledger::{CallTables, Entry, reads},
};
use crate::{
    actor_ledger::{Connection, Ledger},
    store::{
        ledger_place::{Commands, Place, from_place},
        notices::{new_work::NewCall, start::Said},
    },
};

/// The actors `call:<id>` in the open Home. Each request is a new one: when an
/// answer is lost, asking again says what is stored now.
pub trait CallCommands: Send + Sync {
    /// Take these steps, all or none. False if the call is not `from` any more.
    fn advance<'a>(&'a self, from: &'a Record, steps: &'a [Record]) -> Said<'a, bool>;
    /// The ID of the call that gives this review its result.
    fn reserve<'a>(&'a self, call: &'a str, identity: &'a str) -> Said<'a, String>;
    /// False if the call is not over.
    fn dismiss<'a>(&'a self, call: &'a str, dismissed: bool) -> Said<'a, bool>;
    /// The parent has read the result.
    fn read<'a>(&'a self, call: &'a str) -> Said<'a, ()>;
    /// The conversation of the parent was cleared, and has this generation now.
    fn cleared<'a>(&'a self, call: &'a str, before_ms: i64, generation: u64) -> Said<'a, ()>;
    /// What a person is asked for this parent, by the actor `approvals:<parent>`.
    fn approvals<'a>(&'a self, parent: &'a str, command: Command) -> Said<'a, Reply>;
}

#[derive(Default)]
pub(in crate::store) struct Calls {
    pub(super) place: Place<CallTables>,
    commands: Commands<dyn CallCommands>,
    /// This process may already run calls, or start commands and watches.
    running: AtomicBool,
}

impl Calls {
    pub(in crate::store) fn connect(&self, commands: Arc<dyn CallCommands>) {
        self.commands.set(commands);
    }

    pub(in crate::store) fn commands(&self) -> Result<Arc<dyn CallCommands>> {
        self.commands.get()
    }

    /// # Errors
    /// When a runner of this process may have a call in hand.
    pub(in crate::store) fn none_runs(&self) -> Result<()> {
        ensure!(
            !self.running.load(Ordering::Acquire),
            "calls, tasks and watches move only while the Controller starts"
        );
        Ok(())
    }
}

macro_rules! ask {
    ($store:expr, $method:ident($($arg:expr),*), $read:expr) => {
        from_place!($store, CallTables, dispatch!($store, $method($($arg),*)), $read)
    };
}

/// A call of this parent. The ledger knows it by its ID alone.
fn one(db: &Connection, parent: &str, call: &str) -> Result<Option<Entry>> {
    let entry = reads::one(db, call)?;
    Ok(entry.filter(|entry| entry.record.placement.parent_session_id == parent))
}

fn record(entry: Entry) -> Record {
    entry.record
}

fn turn(entry: Entry) -> (Record, Option<i64>) {
    (entry.record, entry.owner_turn)
}

impl Store {
    /// Atomically choose one owner for equivalent captured review input. A new
    /// explicit attempt after an unsuccessful completion can claim the input;
    /// callers already waiting on that attempt must observe its actual failure.
    pub async fn reserve_review_input(&self, record: &Record, identity: &str) -> Result<Record> {
        let stay = self.stay::<CallTables>().await?;
        let Some(home) = stay.home() else {
            return dispatch!(self, reserve_review_input(record, identity));
        };
        let commands = self.moved.calls.commands()?;
        let source = commands.reserve(&record.call_id, identity).await?;
        let source = home.read::<CallTables, _>(move |db| reads::one(db, &source));
        Ok(source.await?.context("review source missing")?.record)
    }

    /// The images in the results of calls that have moved.
    pub(in crate::store) async fn moved_call_images(&self) -> Result<Vec<String>> {
        let stay = self.stay::<CallTables>().await?;
        match stay.home() {
            Some(home) => home.read::<CallTables, _>(reads::images).await,
            None => Ok(Vec::new()),
        }
    }

    /// Recover an immutable attempt selection without re-reading its inputs.
    pub async fn review_input_source(&self, parent: &str, call: &str) -> Result<Option<Record>> {
        let parent_id = parent.to_owned();
        let call_id = call.to_owned();
        ask!(self, review_input_source(parent, call), move |db| {
            let source = reads::source(db, &parent_id, &call_id)?;
            let source =
                source.map(|source| reads::one(db, &source)?.context("review source missing"));
            Ok(source.transpose()?.map(record))
        })
    }

    /// Hide/restore settled rows without deleting idempotency receipts, child
    /// ownership or budget accounting. The terminal predicate wins cancel races.
    pub async fn dismiss_managed_call(
        &self,
        parent: &str,
        id: &str,
        dismissed: bool,
    ) -> Result<bool> {
        let stay = self.stay::<CallTables>().await?;
        let Some(home) = stay.home() else {
            return dispatch!(self, dismiss_managed_call(parent, id, dismissed));
        };
        let of = (parent.to_owned(), id.to_owned());
        let known = home.read::<CallTables, _>(move |db| one(db, &of.0, &of.1));
        if known.await?.is_none() {
            return Ok(false);
        }
        self.moved.calls.commands()?.dismiss(id, dismissed).await
    }
    pub async fn managed_child(&self, parent: &str, child: &str) -> Result<Option<Record>> {
        let parent_id = parent.to_owned();
        let child_id = child.to_owned();
        ask!(self, managed_child(parent, child), move |db| {
            Ok(reads::of_child(db, &parent_id, &child_id, true)?.map(record))
        })
    }
    /// The original (first admitted) call on one of this parent's children.
    pub async fn managed_child_first(&self, parent: &str, child: &str) -> Result<Option<Record>> {
        let parent_id = parent.to_owned();
        let child_id = child.to_owned();
        ask!(self, managed_child_first(parent, child), move |db| {
            Ok(reads::of_child(db, &parent_id, &child_id, false)?.map(record))
        })
    }
    /// How many review rounds one of this parent's children has completed.
    pub async fn managed_child_rounds(&self, parent: &str, child: &str) -> Result<u64> {
        let parent_id = parent.to_owned();
        let child_id = child.to_owned();
        ask!(self, managed_child_rounds(parent, child), move |db| {
            reads::rounds(db, &parent_id, &child_id)
        })
    }
    /// Active or completed non-reused `review` and `design_review` calls in one owner turn.
    pub async fn managed_turn_reviews(&self, parent: &str, owner_turn: i64) -> Result<Vec<Record>> {
        let parent_id = parent.to_owned();
        ask!(self, managed_turn_reviews(parent, owner_turn), move |db| {
            reads::turn_reviews(db, &parent_id, owner_turn)
        })
    }
    pub async fn managed_call(&self, parent: &str, id: &str) -> Result<Option<Record>> {
        let parent_id = parent.to_owned();
        let call = id.to_owned();
        ask!(self, managed_call(parent, id), move |db| {
            Ok(one(db, &parent_id, &call)?.map(record))
        })
    }

    pub async fn managed_call_request(
        &self,
        parent: &str,
        request: &str,
    ) -> Result<Option<Record>> {
        let parent_id = parent.to_owned();
        let request_id = request.to_owned();
        ask!(self, managed_call_request(parent, request), move |db| {
            Ok(reads::by_request(db, &parent_id, &request_id)?.map(record))
        })
    }

    pub async fn managed_calls(&self, parent: &str, before: Option<&str>) -> Result<Vec<Record>> {
        let parent_id = parent.to_owned();
        let before_id = before.map(str::to_owned);
        ask!(self, managed_calls(parent, before), move |db| {
            let page = reads::page(db, &parent_id, before_id.as_deref())?;
            Ok(page.into_iter().map(record).collect())
        })
    }

    /// Every non-terminal call, oldest first, for Controller recovery.
    pub async fn active_managed_calls(&self) -> Result<Vec<Record>> {
        ask!(self, active_managed_calls(), move |db| {
            Ok(reads::active(db)?.into_iter().map(record).collect())
        })
    }

    /// A parent's active and total call counts.
    pub async fn managed_call_counts(&self, parent: &str) -> Result<(u64, u64)> {
        let parent_id = parent.to_owned();
        ask!(self, managed_call_counts(parent), move |db| {
            reads::counts(db, &parent_id)
        })
    }

    /// How many calls the parent admitted in one owner turn, for its per-turn
    /// budget. Calls from before the turn column (`NULL`) belong to no turn.
    pub async fn managed_call_turn_count(&self, parent: &str, owner_turn: i64) -> Result<u64> {
        let parent_id = parent.to_owned();
        ask!(
            self,
            managed_call_turn_count(parent, owner_turn),
            move |db| { reads::turn_count(db, &parent_id, owner_turn) }
        )
    }

    /// Durable `owner_turn` recorded for one managed call (survives Controller restart).
    pub async fn managed_call_owner_turn(
        &self,
        parent: &str,
        call_id: &str,
    ) -> Result<Option<i64>> {
        let parent_id = parent.to_owned();
        let call = call_id.to_owned();
        ask!(self, managed_call_owner_turn(parent, call_id), move |db| {
            Ok(one(db, &parent_id, &call)?.and_then(|entry| entry.owner_turn))
        })
    }

    /// Resolve a prior managed call referenced by `escalated_from` (`call_id`,
    /// `child_session_id`, or `request_id`) together with its durable `owner_turn`.
    pub async fn find_managed_call_for_escalation(
        &self,
        parent: &str,
        ref_id: &str,
    ) -> Result<Option<(Record, Option<i64>)>> {
        let parent_id = parent.to_owned();
        let reference = ref_id.to_owned();
        ask!(
            self,
            find_managed_call_for_escalation(parent, ref_id),
            move |db| { Ok(reads::find(db, &parent_id, &reference)?.map(turn)) }
        )
    }

    /// Recent terminal managed calls with their durable `owner_turn`, used at
    /// Controller startup (`runner::recover`) to reconcile any still-open P10
    /// reservations.
    pub async fn terminal_managed_calls_for_reconciliation(
        &self,
        limit: i64,
    ) -> Result<Vec<(Record, Option<i64>)>> {
        ask!(
            self,
            terminal_managed_calls_for_reconciliation(limit),
            move |db| { Ok(reads::ended(db, limit)?.into_iter().map(turn).collect()) }
        )
    }

    /// Durable `owner_user_id` for a managed call's parent session.
    pub async fn managed_call_parent_owner(&self, parent: &str) -> Result<Option<String>> {
        dispatch!(self, managed_call_parent_owner(parent))
    }

    /// Returns the original record after duplicate admission. A caller must
    /// claim Queued -> Starting using CAS; inserting/observing grants no launch.
    pub async fn admit_managed_call(&self, record: &Record, request: &Request) -> Result<Record> {
        self.admit_managed_call_in_turn(record, request, None).await
    }

    /// Like [`Self::admit_managed_call`], also recording the owner turn the
    /// call counts against. A duplicate admission keeps the original row and
    /// its turn.
    pub async fn admit_managed_call_in_turn(
        &self,
        record: &Record,
        request: &Request,
        owner_turn: Option<i64>,
    ) -> Result<Record> {
        Self::check_call_admission(record, request)?;
        // Kept until the commit, so that no call is left behind by a move.
        let stay = self.stay::<CallTables>().await?;
        if stay.home().is_none() {
            return dispatch!(
                self,
                admit_managed_call(record, request, owner_turn, Leased::default())
            );
        }
        drop(stay);
        self.admit_in_home(record, request, owner_turn, None).await
    }

    /// Record a call that a person has allowed, once the calls are in the ledger. It is
    /// refused there if the approval was taken back meanwhile.
    pub async fn admit_launched_managed_call(
        &self,
        record: &Record,
        request: &Request,
        owner_turn: Option<i64>,
        approval: &str,
    ) -> Result<Record> {
        Self::check_call_admission(record, request)?;
        self.admit_in_home(record, request, owner_turn, Some(approval))
            .await
    }

    /// Only ordinary, owned sessions receive a push. The import uses the
    /// same predicate. The owner used for access control stays unchanged.
    pub async fn call_notification_owner(&self, parent: &str) -> Result<Option<String>> {
        Ok(crate::store::observed_sql::query_scalar(
            "SELECT owner_user_id FROM sessions WHERE id=? AND system=FALSE AND owner_user_id IS NOT NULL",
        ).bind(parent).fetch_optional(&self.sqlite().pool).await?)
    }

    async fn admit_in_home(
        &self,
        record: &Record,
        request: &Request,
        owner_turn: Option<i64>,
        approval: Option<&str>,
    ) -> Result<Record> {
        let parent = &record.placement.parent_session_id;
        let new = NewCall {
            record,
            request,
            owner_turn,
            owner: self.call_notification_owner(parent).await?,
            approval,
        };
        let first = self.moved.new_work.get()?.call(new).await?;
        let first = self.managed_call(parent, &first).await?;
        first.context("managed call admission missing")
    }

    /// Whether the sessions of a call that waits still hold it. If not, it has to end
    /// without a start. A call of the main Store needs no such word.
    ///
    /// # Errors
    /// When a session did not answer. Then the call must not start yet.
    pub async fn managed_call_may_start(&self, record: &Record) -> Result<bool> {
        if !self.calls_have_moved().await? {
            return Ok(true);
        }
        self.moved.new_work.get()?.call_may_start(record).await
    }

    /// Whether a person dismissed this call from the session's list.
    pub async fn managed_call_dismissed(&self, parent: &str, id: &str) -> Result<bool> {
        let parent_id = parent.to_owned();
        let call = id.to_owned();
        ask!(self, managed_call_dismissed(parent, id), move |db| {
            Ok(one(db, &parent_id, &call)?.is_some_and(|entry| entry.dismissed))
        })
    }

    /// Private dispatch input. Product projections deliberately return only Record.
    pub async fn managed_call_input(&self, parent: &str, id: &str) -> Result<Option<Request>> {
        let parent_id = parent.to_owned();
        let call = id.to_owned();
        ask!(self, managed_call_input(parent, id), move |db| {
            Ok(one(db, &parent_id, &call)?.map(|entry| entry.request))
        })
    }

    pub async fn advance_managed_call(&self, previous: &Record, next: &Record) -> Result<bool> {
        self.advance_managed_call_through(previous, std::slice::from_ref(next))
            .await
    }

    /// Commit consecutive transitions of one call in a single transaction:
    /// either every step lands or none does. A crash can therefore never
    /// leave an intermediate state that recovery would read differently,
    /// such as a withdrawn call left `Stopping` whose stop grace would then
    /// stop its child.
    pub async fn advance_managed_call_through(
        &self,
        previous: &Record,
        steps: &[Record],
    ) -> Result<bool> {
        ensure!(!steps.is_empty(), "empty managed call transition");
        let mut current = previous;
        for next in steps {
            ensure!(
                current.accepts(next) || current.accepts_cancel_request(next),
                "invalid managed call transition"
            );
            current = next;
        }
        let stay = self.stay::<CallTables>().await?;
        if stay.home().is_none() {
            let outbox = self
                .outbox_for(
                    steps
                        .iter()
                        .any(|step| super::rules::occurrence(step).is_some()),
                )
                .await?;
            return dispatch!(
                self,
                advance_managed_call_through(previous, steps, outbox.home())
            );
        }
        self.moved.calls.commands()?.advance(previous, steps).await
    }

    /// The actor of this call tells its parent of the end. Then nobody else may.
    ///
    /// # Errors
    /// When it is not known who does. Then nobody may either.
    pub async fn calls_tell_themselves(&self) -> Result<bool> {
        Ok(self.stay::<CallTables>().await?.home().is_some())
    }

    /// Before the first runner starts, or anything else that has a call, a command,
    /// a browser or a watch in hand. From here on this process moves none of them.
    pub fn calls_may_run(&self) {
        self.moved.calls.running.store(true, Ordering::Release);
    }

    /// Give the calls the open Home, whose actors change them once they have moved.
    ///
    /// # Errors
    /// When they are lost, or either place cannot be read.
    pub async fn connect_calls(
        &self,
        ledger: &Ledger,
        commands: Arc<dyn CallCommands>,
    ) -> Result<()> {
        self.moved.calls.connect(commands);
        self.connect_domain::<CallTables>(ledger).await
    }
}
