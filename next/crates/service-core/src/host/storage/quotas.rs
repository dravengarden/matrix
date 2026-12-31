//! The provider limits of the signed-in accounts, by the rules of the old
//! service: read at start and then every five minutes, one question per
//! account at a time, later after failures. A person shares the same interval.
//! Google is asked by the Machine's reader, Codex by a worker that already
//! runs. Neither starts a turn, a worker or a sign-in.
use super::*;
use crate::join::quota::{self, Outcome};
use std::collections::BTreeSet;
use std::sync::Mutex;

/// How often the timer looks for an account that is due.
const LOOK: Duration = Duration::from_secs(60);
/// The least time between two accounts of one provider: two in two minutes.
const SPACING: u64 = 60_000;
const WINDOW: u64 = 120_000;
// The Machine ends its reader after 25 seconds, the page waits for 30.
const READER: Duration = Duration::from_secs(28);

#[derive(Default)]
struct State {
    busy: BTreeSet<String>,
    failed: BTreeMap<String, &'static str>,
    /// The sign-in that the provider refused.
    refused: BTreeMap<String, u64>,
    /// A provider that failed repeatedly is not asked for its other accounts.
    paused: BTreeMap<String, u64>,
}
type Asked = Option<tokio::sync::oneshot::Receiver<login::Answer>>;
type Google = dyn Fn(&Route, u64, &dyn Fn(u64) -> Result<bool>) -> Result<Asked> + Send + Sync;
type Claim<'a> = &'a dyn Fn(&machine_link::Session) -> Result<Option<String>, Error>;
type Codex = dyn Fn(&Route, u64, Claim<'_>) -> Result<bool, Error> + Send + Sync;
pub(in crate::host) struct Quotas {
    routes: Routes,
    google: Box<Google>,
    codex: Box<Codex>,
    db: Journal,
    state: Mutex<State>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::host) enum Answer {
    Read,
    /// Asked not long ago, or the question is open. Nothing left.
    NotDue,
    /// No account, Machine or worker that could be asked. Nothing left.
    Unavailable,
    Failed(&'static str),
    Silent,
}
impl Answer {
    /// The body of a refusal is one fixed word.
    pub(super) fn response(self) -> (StatusCode, &'static str) {
        match self {
            Self::Read => (StatusCode::NO_CONTENT, ""),
            Self::NotDue => (StatusCode::TOO_MANY_REQUESTS, ""),
            Self::Unavailable => (StatusCode::CONFLICT, ""),
            Self::Failed(code) => (StatusCode::BAD_GATEWAY, code),
            Self::Silent => (StatusCode::GATEWAY_TIMEOUT, ""),
        }
    }
    /// How a question that left ended. Nothing for one that did not leave.
    fn outcome(self) -> Option<Outcome> {
        match self {
            Self::NotDue | Self::Unavailable => None,
            Self::Read => Some(Outcome::Read),
            Self::Failed("authentication_required") => Some(Outcome::SignIn),
            Self::Failed("throttled" | "location_unsupported") => Some(Outcome::Throttled),
            Self::Failed(_) | Self::Silent => Some(Outcome::Failed),
        }
    }
}

struct Busy(Arc<Quotas>, String);
impl Drop for Busy {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().busy.remove(&self.1);
    }
}

fn generation(route: &Route) -> Option<u64> {
    route.login()?.usage_login()
}

fn readable(route: &Route) -> Option<&str> {
    let provider = route.account.as_ref()?.provider.as_str();
    matches!(provider, "codex" | "antigravity").then_some(provider)
}

/// An account on several Machines is asked once, under its own name.
fn asks(route: &Route) -> bool {
    let further = |a: &Arc<Account>| a.another_place(&route.scope);
    readable(route).is_some() && !route.account.as_ref().is_some_and(further)
}

impl Quotas {
    pub(in crate::host) fn new(routes: &Routes, machines: Arc<Machines>, db: Journal) -> Arc<Self> {
        let google = machines.clone();
        Self::with(
            routes,
            db,
            Box::new(move |route, at, reserve| google.read_limits(route, at, reserve)),
            Box::new(move |route, generation, claim| {
                let link = machines.link(&route.machine);
                link.read_windows(&route.scope, generation, claim)
            }),
        )
    }
    pub(in crate::host) fn with(
        routes: &Routes,
        db: Journal,
        google: Box<Google>,
        codex: Box<Codex>,
    ) -> Arc<Self> {
        Arc::new(Self {
            routes: routes.clone(),
            google,
            codex,
            db,
            state: Mutex::default(),
        })
    }

    pub(in crate::host) async fn run(
        self: Arc<Self>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) {
        while !*stop.borrow() {
            // Oldest first, so that the spacing favours no account.
            let mut accounts: Vec<_> = self
                .routes
                .iter()
                .filter(|(_, route)| asks(route))
                .map(|(label, _)| (self.pace(label).map_or(0, |p| p.last), label.clone()))
                .collect();
            accounts.sort();
            let round = async {
                for (_, label) in accounts {
                    self.refresh(&label).await;
                }
                tokio::time::sleep(LOOK).await;
            };
            tokio::select! { _ = stop.changed() => break, () = round => {} }
        }
    }

    /// A later sign-in than the refused one is asked after the interval.
    fn renewed(&self, label: &str) -> bool {
        let generation = self.routes.get(label).and_then(generation);
        let refused = self.state.lock().unwrap().refused.get(label).copied();
        refused.is_some() && refused != generation
    }
    fn pace(&self, label: &str) -> Option<quota::Pace> {
        self.paced(label).ok().flatten()
    }
    /// The last question of this account, on whatever Machine it was asked.
    fn paced(&self, label: &str) -> Result<Option<quota::Pace>> {
        let renewed = self.renewed(label);
        let mut last = None;
        for (scope, _) in places(&self.routes, label) {
            let pace = self.db.read_with(|tx| quota::pace(tx, scope, renewed))?;
            last = newer(last, pace, |p| p.last);
        }
        Ok(last)
    }

    pub(in crate::host) fn state(&self, label: &str) -> Result<Option<QuotaRefresh>> {
        let pace = self.paced(label)?;
        let state = self.state.lock().unwrap();
        Ok(pace.map(|p| QuotaRefresh {
            last_ms: p.last,
            next_ms: p.next,
            busy: state.busy.contains(label),
            failed: (p.failures > 0).then(|| {
                state
                    .failed
                    .get(label)
                    .copied()
                    .unwrap_or("no_reading")
                    .into()
            }),
        }))
    }

    /// Whether this account and its provider may be asked now.
    fn due(&self, label: &str, provider: &str, at: u64) -> bool {
        if self.pace(label).is_some_and(|p| at < p.next) {
            return false;
        }
        let paused = self.state.lock().unwrap().paused.get(provider).copied();
        paused.is_none_or(|until| at >= until)
            && self
                .routes
                .iter()
                .filter(|(other, r)| *other != label && asks(r) && readable(r) == Some(provider))
                .all(|(other, _)| self.pace(other).is_none_or(|p| at >= p.last + SPACING))
    }

    /// One question. It goes on when the person who asked has left.
    pub(in crate::host) async fn refresh(self: &Arc<Self>, label: &str) -> Answer {
        let this = self.clone();
        // An alias on a second Machine must not get its own interval or busy bit.
        let label = self
            .routes
            .get(label)
            .and_then(|r| r.login())
            .filter(|l| l.google())
            .and_then(|l| l.stands_for())
            .unwrap_or(label)
            .to_owned();
        tokio::spawn(async move { this.ask(label).await })
            .await
            .unwrap_or(Answer::Unavailable)
    }

    async fn ask(self: Arc<Self>, label: String) -> Answer {
        let Some(route) = self.routes.get(&label).cloned() else {
            return Answer::Unavailable;
        };
        let Some(provider) = readable(&route).map(str::to_owned) else {
            return Answer::Unavailable;
        };
        if !self.state.lock().unwrap().busy.insert(label.clone()) {
            return Answer::NotDue;
        }
        let _busy = Busy(self.clone(), label.clone());
        let look = (self.clone(), label.clone(), provider.clone());
        let due = tokio::task::spawn_blocking(move || look.0.due(&look.1, &look.2, now())).await;
        if !matches!(due, Ok(true)) {
            return Answer::NotDue;
        }
        let mut asked = label.clone();
        let answer = if provider == "codex" {
            // A worker on any Machine of the account can answer.
            let places = places(&self.routes, &label);
            let places: Vec<_> = places.into_iter().map(|(_, r)| r.clone()).collect();
            let mut answer = Answer::Unavailable;
            for place in places {
                asked = place.scope.clone();
                answer = self.windows(place).await;
                if answer != Answer::Unavailable {
                    break;
                }
            }
            answer
        } else {
            let mut answer = Answer::Unavailable;
            for (_, place) in places(&self.routes, &label) {
                answer = self.limits(place.clone(), label.clone()).await;
                if answer != Answer::Unavailable {
                    break;
                }
            }
            answer
        };
        let Some(outcome) = answer.outcome() else {
            return answer;
        };
        let (this, scope) = (self.clone(), asked);
        let settled =
            tokio::task::spawn_blocking(move || quota::settle(&this.db, &scope, outcome)).await;
        let failures = settled.ok().and_then(Result::ok).unwrap_or(0);
        let mut state = self.state.lock().unwrap();
        state.refused.remove(&label);
        match answer {
            Answer::Failed(code) => state.failed.insert(label.clone(), code),
            _ => state.failed.remove(&label),
        };
        if outcome == Outcome::SignIn {
            let generation = generation(&route);
            state.refused.insert(label, generation.unwrap_or_default());
        } else if failures > 2 {
            let pause = (WINDOW << (failures - 2).min(10)).min(3_600_000);
            state.paused.insert(provider, now() + pause);
        }
        answer
    }

    async fn limits(self: &Arc<Self>, route: Route, scope: String) -> Answer {
        let (this, label) = (self.clone(), scope.clone());
        let asked = tokio::task::spawn_blocking(move || {
            let row = provider(&route, "", false)?;
            anyhow::ensure!(
                row.signed_in
                    && !row.pending
                    && !row.uncertain
                    && row.holds.is_empty()
                    && route.guard.valid(),
                "account unavailable"
            );
            let generation = generation(&route).context("no current login")?;
            let renewed = this.renewed(&label);
            (this.google)(&route, now(), &|at| {
                quota::reserve_limits(&this.db, &label, at, renewed)
            })
            .map(|r| r.map(|r| (r, generation)))
        })
        .await;
        let (answer, generation) = match asked {
            Ok(Ok(Some(asked))) => asked,
            Ok(Ok(None)) => return Answer::NotDue,
            _ => return Answer::Unavailable,
        };
        match tokio::time::timeout(READER, answer).await {
            Ok(Ok(Ok(quota))) => {
                let db = self.db.clone();
                let saved = tokio::task::spawn_blocking(move || {
                    quota::record_limits(&db, &scope, generation, &quota)
                })
                .await;
                if matches!(saved, Ok(Ok(()))) {
                    Answer::Read
                } else {
                    Answer::Failed("no_reading")
                }
            }
            Ok(Ok(Err(code))) => Answer::Failed(code),
            Ok(Err(_)) => Answer::Failed("no_reading"),
            Err(_) => Answer::Silent,
        }
    }

    async fn windows(self: &Arc<Self>, route: Route) -> Answer {
        let at = now();
        let (this, scope) = (self.clone(), route.scope.clone());
        let send = tokio::task::spawn_blocking(move || {
            let row = provider(&route, "", false).map_err(|_| Error::Account)?;
            if !row.signed_in || row.pending || row.uncertain || !row.holds.is_empty() {
                return Err(Error::Account);
            }
            let renewed = this.renewed(&route.scope);
            (this.codex)(&route, row.generation, &|b| {
                if !route.guard.valid()
                    || route.account.as_ref().and_then(|a| a.generation()) != Some(row.generation)
                    || route
                        .authority
                        .state(&route.scope)
                        .map_err(|_| Error::Account)?
                        .hold_for(None)
                        .is_some()
                {
                    return Err(Error::Account);
                }
                match route
                    .service
                    .claim_windows(b, at, renewed)
                    .map_err(|_| Error::Storage)?
                {
                    Some(true) => Ok(Some(format!("windows:{at}"))),
                    Some(false) => Err(Error::Limit),
                    None => Ok(None),
                }
            })
        })
        .await;
        match send {
            Ok(Ok(true)) => {}
            Ok(Err(Error::Limit)) => return Answer::NotDue,
            _ => return Answer::Unavailable,
        }
        // Wait only for the answer to this question. Never ask again on timeout.
        for _ in 0..110 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            match quota::answered(&self.db, &scope, at) {
                Ok(Some(true)) => return Answer::Read,
                Ok(None) => {}
                _ => return Answer::Failed("no_reading"),
            }
        }
        Answer::Silent
    }
}
