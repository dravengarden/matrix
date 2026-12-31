//! Questions about the checkout of one session. Nothing is kept, a lost
//! answer is only asked again by the person.
use super::*;
use machine_wire::{AdapterPayload, CheckoutView, FileSearch, MachineEvent, SearchOperation};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::VecDeque,
    path::{Component, Path},
    time::Instant,
};

pub(crate) const FILES: usize = 20;
const NAME_BYTES: usize = 1024;
const OPEN: usize = 4;
const OPEN_FOR_SESSION: usize = 2;
// One Review tab fans out into several concurrent reads. Bound the local
// backlog separately from the requests the Machine has actually received.
pub(super) const WAITERS: usize = 16;
const WAIT_FOR_SLOT: Duration = Duration::from_millis(1500);
const RETRY: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq)]
pub(in crate::host) enum Refusal {
    Away,
    Full,
    Slow,
    Unavailable,
    /// One of the fixed reasons of the program, and its status here.
    Said((u16, &'static str)),
}
type Answer = Result<Value, Refusal>;

const SAID: [(u16, &str); 6] = [
    (404, "no such file here"),
    (404, "no repository here"),
    (403, "a file named like a secret stays closed"),
    (409, "the file has changed"),
    (413, "the file is too large"),
    (504, "too much to read"),
];

/// Names and contents count apart, so that neither holds up the other.
pub(super) struct Searches {
    prefix: &'static str,
    per_second: usize,
    patience: Duration,
    /// At once, in all and for one session.
    most: (usize, usize),
    open: BTreeMap<String, (String, oneshot::Sender<Answer>)>,
    recent: VecDeque<Instant>,
}

impl Searches {
    pub(super) fn names() -> Self {
        Self::new(
            "files-",
            10,
            Duration::from_secs(4),
            (OPEN, OPEN_FOR_SESSION),
        )
    }

    pub(super) fn views() -> Self {
        Self::new(
            "view-",
            20,
            Duration::from_secs(9),
            (OPEN, OPEN_FOR_SESSION),
        )
    }

    /// Steps of read programs. Each of the 6 programs, 2 for one session,
    /// has one poll of up to 10 seconds, 4 answers and a cancellation.
    pub(super) fn programs() -> Self {
        Self::new("program-", 400, Duration::from_secs(14), (36, 12))
    }

    fn new(
        prefix: &'static str,
        per_second: usize,
        patience: Duration,
        most: (usize, usize),
    ) -> Self {
        Self {
            prefix,
            per_second,
            patience,
            most,
            open: BTreeMap::new(),
            recent: VecDeque::new(),
        }
    }

    fn admits(&mut self, session: &str, now: Instant) -> bool {
        self.open.retain(|_, (_, waiting)| !waiting.is_closed());
        while (self.recent.front()).is_some_and(|at| now - *at >= Duration::from_secs(1)) {
            self.recent.pop_front();
        }
        let same = self.open.values().filter(|(s, _)| s == session).count();
        self.open.len() < self.most.0 && same < self.most.1 && self.recent.len() < self.per_second
    }

    pub(super) fn disconnected(&mut self) {
        self.open.clear();
    }

    /// Whether the event answers a search, also one nobody waits for any more.
    pub(super) fn answered(&mut self, event: &MachineEvent) -> bool {
        let MachineEvent::AdapterResponse {
            request_id,
            accepted,
            payload,
            detail,
            ..
        } = event
        else {
            return false;
        };
        if let Some((_, waiting)) = self.open.remove(request_id) {
            let answer = if *accepted {
                payload.clone().ok_or(Refusal::Unavailable)
            } else if detail
                .as_deref()
                .is_some_and(|text| text.contains("too many file searches"))
            {
                Err(Refusal::Full)
            } else if detail.as_deref() == Some("Code adapter is not configured on this Machine") {
                Err(Refusal::Said((
                    503,
                    "The Machine has no checkout reader configured",
                )))
            } else {
                let said = (SAID.into_iter()).find(|(_, text)| detail.as_deref() == Some(text));
                Err(said.map_or(Refusal::Unavailable, Refusal::Said))
            };
            let _ = waiting.send(answer);
        }
        request_id.starts_with(self.prefix)
    }
}

#[derive(Deserialize)]
struct Found {
    #[serde(rename = "type")]
    _operation: SearchOperation,
    value: Vec<String>,
}

fn names(payload: &Value) -> Result<Vec<String>, Refusal> {
    let mut found = Found::deserialize(payload).map_err(|_| Refusal::Unavailable)?;
    found.value.retain(|name| {
        !name.trim().is_empty()
            && name.len() <= NAME_BYTES
            && !name.chars().any(char::is_control)
            && Path::new(name)
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
    });
    found.value.truncate(FILES);
    Ok(found.value)
}

impl Machines {
    pub(in crate::host) async fn search(
        self: Arc<Self>,
        machine: String,
        session: String,
        root: String,
        query: String,
    ) -> Result<Vec<String>, Refusal> {
        let search = AdapterPayload::Files(FileSearch {
            root,
            operation: SearchOperation::Search,
            query,
            limit: FILES as u32,
        });
        let answer = self.look(machine, session, search).await?;
        names(&answer)
    }

    pub(in crate::host) async fn view(
        self: Arc<Self>,
        machine: String,
        session: String,
        view: CheckoutView,
    ) -> Answer {
        self.look(machine, session, AdapterPayload::View(view))
            .await
    }

    /// One step of a read program on the Machine of its worker.
    pub(in crate::host) async fn program(
        self: Arc<Self>,
        machine: String,
        session: String,
        step: machine_wire::ProgramStep,
    ) -> Answer {
        let request = machine_wire::ProgramRequest::Program {
            session: session.clone(),
            step,
        };
        self.look(machine, session, AdapterPayload::Program(request))
            .await
    }

    async fn look(
        self: Arc<Self>,
        machine: String,
        session: String,
        payload: AdapterPayload,
    ) -> Answer {
        let patience = match payload {
            AdapterPayload::View(_) => Searches::views().patience,
            AdapterPayload::Program(_) => Searches::programs().patience,
            _ => Searches::names().patience,
        };
        let wait_for_view = matches!(&payload, AdapterPayload::View(view)
            if !matches!(view, CheckoutView::Extension(_)));
        let work = async {
            let began = Instant::now();
            let mut waiting = None;
            loop {
                let (peers, name) = (self.clone(), machine.clone());
                let (session, payload) = (session.clone(), payload.clone());
                let sent = spawn_blocking(move || peers.ask(&name, session, payload))
                    .await
                    .map_err(|_| Refusal::Unavailable)?;
                match sent {
                    Ok(Some(answer)) => {
                        drop(waiting);
                        return answer.await.unwrap_or(Err(Refusal::Away));
                    }
                    // A worker write goes first. It is short.
                    Ok(None) => {}
                    // Full here is local and precedes dispatch. Never resubmit
                    // after sending, including on a lost reply or a busy reader.
                    Err(Refusal::Full) if wait_for_view && began.elapsed() < WAIT_FOR_SLOT => {
                        if waiting.is_none() {
                            let peer = self.peers.get(&machine).ok_or(Refusal::Unavailable)?;
                            waiting =
                                Some(peer.view_waiters.try_acquire().map_err(|_| Refusal::Full)?);
                        }
                    }
                    Err(reason) => return Err(reason),
                }
                tokio::time::sleep(RETRY).await;
            }
        };
        timeout(patience, work).await.unwrap_or(Err(Refusal::Slow))
    }

    fn ask(
        &self,
        machine: &str,
        session: String,
        payload: AdapterPayload,
    ) -> Result<Option<oneshot::Receiver<Answer>>, Refusal> {
        let peer = self.peers.get(machine).ok_or(Refusal::Unavailable)?;
        let mut state = peer.presence.lock().unwrap();
        let conn = state
            .active
            .filter(|_| state.away.is_none() && !*self.stop.borrow())
            .ok_or(Refusal::Away)?;
        let now = Instant::now();
        let asked = match payload {
            AdapterPayload::View(_) => &mut state.views,
            AdapterPayload::Program(_) => &mut state.programs,
            _ => &mut state.searches,
        };
        if !asked.admits(&session, now) {
            return Err(Refusal::Full);
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| Refusal::Unavailable)?;
        let id = format!("{}{:032x}", asked.prefix, u128::from_be_bytes(bytes));
        match peer.link.search_files(conn, id.clone(), payload) {
            Ok(()) => {}
            Err(Error::Busy) => return Ok(None),
            Err(_) => return Err(Refusal::Away),
        }
        let (tx, rx) = oneshot::channel();
        asked.recent.push_back(now);
        asked.open.insert(id, (session, tx));
        Ok(Some(rx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn open(searches: &mut Searches, id: &str, session: &str) -> oneshot::Receiver<Answer> {
        let (tx, rx) = oneshot::channel();
        searches.open.insert(id.into(), (session.into(), tx));
        rx
    }

    #[test]
    fn limits_open_searches_and_their_rate() {
        let now = Instant::now();
        let mut searches = Searches::names();
        let first = open(&mut searches, "files-1", "a");
        assert!(searches.admits("a", now));
        let second = open(&mut searches, "files-2", "a");
        assert!(!searches.admits("a", now));
        assert!(searches.admits("b", now));
        let others = [
            open(&mut searches, "files-3", "b"),
            open(&mut searches, "files-4", "c"),
        ];
        assert!(!searches.admits("d", now));
        // A search given up by its reader makes room.
        drop((first, second, others));
        assert!(searches.admits("a", now));

        searches.recent.extend([now; 10]);
        assert!(!searches.admits("a", now + Duration::from_millis(999)));
        assert!(searches.admits("a", now + Duration::from_secs(1)));
    }

    #[test]
    fn passes_only_names_inside_the_checkout() {
        let found = |value| names(&json!({"type":"search","value":value}));
        assert_eq!(
            found(json!([
                "src/a b.rs",
                "../x",
                "/etc/x",
                "",
                "a\nb",
                "a/../../x"
            ])),
            Ok(vec!["src/a b.rs".into()])
        );
        assert_eq!(found(json!(vec!["x"; 30])).unwrap().len(), FILES);
        for wrong in [json!({"type":"file","value":[]}), json!({}), json!(["x"])] {
            assert_eq!(names(&wrong), Err(Refusal::Unavailable));
        }
    }
}
