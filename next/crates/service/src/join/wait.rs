//! Connection-local start status. Outcomes still come only from attempts.
use super::*;
use account_authority as ac;
use std::time::{Duration, Instant};

pub(super) const START_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Runtime {
    pub(super) waiting: BTreeMap<String, (String, String, Vec<String>)>,
    pub(super) sent: BTreeMap<String, (String, Instant)>,
    pub(super) gates: BTreeMap<String, std::mem::Discriminant<StartGate>>,
    pub(super) retry_idle: BTreeMap<String, Instant>,
    pub(super) idle: BTreeMap<String, (String, u64, Instant)>,
    pub(super) person: BTreeMap<String, person_send::Sent>,
}

impl Joined {
    /// The Machine line is gone. Nothing waits for the next one.
    pub fn disconnected(&self) {
        let ended = std::mem::take(&mut *self.runtime.lock().unwrap());
        for session in ended.person.keys() {
            self.changed(session);
        }
        if self.notices.receiver_count() == 0 {
            return;
        }
        // The socket owner holds the presence lock. Read the affected names
        // off the async thread, without marking any worker as exited.
        let service = self.clone();
        tokio::task::spawn_blocking(move || {
            let sessions = service.db.read_with(|tx| {
                let mut rows = tx.prepare("SELECT session FROM service_runs WHERE exited=0")?;
                let mut names = Vec::new();
                for row in rows.query_map([], |r| r.get::<_, String>(0))? {
                    let id = row?;
                    if Self::registration_in(tx, &id)?
                        .is_some_and(|r| r.account().unwrap_or(&service.original) == service.scope)
                    {
                        names.push(id);
                    }
                }
                Ok(names)
            });
            if let Ok(names) = sessions {
                for id in names {
                    service.changed(&id);
                }
            }
        });
    }
    pub(super) fn wait_for(
        &self,
        a: &ac::Attempt,
        state: &ac::State,
        reopening: bool,
        r: &ac::Refusal,
    ) {
        let mut holders = Vec::new();
        let reason = match r.why {
            ac::Reason::SessionsAtOnce => {
                holders = state
                    .sessions
                    .iter()
                    .filter(|(_, s)| s.start.is_some())
                    .map(|(k, _)| k.clone())
                    .collect();
                format!(
                    "Waiting for a free start place. Occupied by {}",
                    holders.join(", ")
                )
            }
            ac::Reason::Pace | ac::Reason::StartsPerHour => {
                let why = if r.why == ac::Reason::StartsPerHour {
                    "hourly start limit"
                } else if reopening {
                    "start pacing after restart"
                } else {
                    "start pacing"
                };
                format!(
                    "Waiting for {why}. Next check in {} ms.",
                    r.again_ms.unwrap_or(1000)
                )
            }
            _ => return,
        };
        self.runtime.lock().unwrap().waiting.insert(
            a.session.clone(),
            (a.id.clone(), reason.chars().take(512).collect(), holders),
        );
    }
    pub(super) fn waiting_start(&self, s: &str, id: &str) -> Option<Start> {
        let rt = self.runtime.lock().unwrap();
        let (attempt, reason, _) = rt.waiting.get(s)?;
        (attempt == id).then(|| {
            Start::Pending(Pending {
                tag: PendingTag::Waiting,
                reason: reason.clone(),
            })
        })
    }
    pub(super) fn live_start(&self, s: &str, id: &str) -> bool {
        self.runtime
            .lock()
            .unwrap()
            .sent
            .get(s)
            .is_some_and(|(a, t)| a == id && t.elapsed() < START_TIMEOUT)
    }
}
