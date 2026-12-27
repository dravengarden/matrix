//! File names from the checkout of one session. Nothing is kept, a lost
//! answer is only asked again by the person.
use super::*;
use machine_wire::{FileSearch, MachineEvent, SearchOperation};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    path::{Component, Path},
    time::Instant,
};

pub(crate) const FILES: usize = 20;
const NAME_BYTES: usize = 1024;
const OPEN: usize = 4;
const OPEN_FOR_SESSION: usize = 2;
const PER_SECOND: usize = 10;
const PATIENCE: Duration = Duration::from_secs(4);
const RETRY: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq)]
pub(in crate::host) enum Refusal {
    Away,
    Full,
    Slow,
    Unavailable,
}
type Answer = Result<Vec<String>, Refusal>;

#[derive(Default)]
pub(super) struct Searches {
    open: BTreeMap<String, (String, oneshot::Sender<Answer>)>,
    recent: VecDeque<Instant>,
}

impl Searches {
    fn admits(&mut self, session: &str, now: Instant) -> bool {
        self.open.retain(|_, (_, waiting)| !waiting.is_closed());
        while (self.recent.front()).is_some_and(|at| now - *at >= Duration::from_secs(1)) {
            self.recent.pop_front();
        }
        let same = self.open.values().filter(|(s, _)| s == session).count();
        self.open.len() < OPEN && same < OPEN_FOR_SESSION && self.recent.len() < PER_SECOND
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
                names(payload.as_ref())
            } else if detail
                .as_deref()
                .is_some_and(|text| text.contains("too many file searches"))
            {
                Err(Refusal::Full)
            } else {
                Err(Refusal::Unavailable)
            };
            let _ = waiting.send(answer);
        }
        request_id.starts_with("files-")
    }
}

#[derive(Deserialize)]
struct Found {
    #[serde(rename = "type")]
    _operation: SearchOperation,
    value: Vec<String>,
}

fn names(payload: Option<&serde_json::Value>) -> Answer {
    let Some(mut found) = payload.and_then(|value| Found::deserialize(value).ok()) else {
        return Err(Refusal::Unavailable);
    };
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
    ) -> Answer {
        let work = async {
            loop {
                let (peers, name, session) = (self.clone(), machine.clone(), session.clone());
                let search = FileSearch {
                    root: root.clone(),
                    operation: SearchOperation::Search,
                    query: query.clone(),
                    limit: FILES as u32,
                };
                let sent = spawn_blocking(move || peers.ask(&name, session, search))
                    .await
                    .map_err(|_| Refusal::Unavailable)?;
                // A write to a worker goes first. It is short.
                let Some(answer) = sent? else {
                    tokio::time::sleep(RETRY).await;
                    continue;
                };
                return answer.await.unwrap_or(Err(Refusal::Away));
            }
        };
        timeout(PATIENCE, work).await.unwrap_or(Err(Refusal::Slow))
    }

    fn ask(
        &self,
        machine: &str,
        session: String,
        search: FileSearch,
    ) -> Result<Option<oneshot::Receiver<Answer>>, Refusal> {
        let peer = self.peers.get(machine).ok_or(Refusal::Unavailable)?;
        let mut state = peer.presence.lock().unwrap();
        let conn = state
            .active
            .filter(|_| state.away.is_none() && !*self.stop.borrow())
            .ok_or(Refusal::Away)?;
        let now = Instant::now();
        if !state.searches.admits(&session, now) {
            return Err(Refusal::Full);
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| Refusal::Unavailable)?;
        let id = format!("files-{:032x}", u128::from_be_bytes(bytes));
        match peer.link.search_files(conn, id.clone(), search) {
            Ok(()) => {}
            Err(Error::Busy) => return Ok(None),
            Err(_) => return Err(Refusal::Away),
        }
        let (tx, rx) = oneshot::channel();
        state.searches.recent.push_back(now);
        state.searches.open.insert(id, (session, tx));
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
        let mut searches = Searches::default();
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

        searches.recent.extend([now; PER_SECOND]);
        assert!(!searches.admits("a", now + Duration::from_millis(999)));
        assert!(searches.admits("a", now + Duration::from_secs(1)));
    }

    #[test]
    fn passes_only_names_inside_the_checkout() {
        let found = |value| names(Some(&json!({"type":"search","value":value})));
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
            assert_eq!(names(Some(&wrong)), Err(Refusal::Unavailable));
        }
        assert_eq!(names(None), Err(Refusal::Unavailable));
    }
}
