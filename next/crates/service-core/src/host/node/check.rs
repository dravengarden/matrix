//! Whether a node still says what the main says. Its copy is right by the sums
//! of each change, so this looks for what those cannot tell: a page that became
//! another one on a disk or that the main did not notice, and a read whose
//! answer depends on more than the copy, such as other settings.
//!
//! The main answers a question here as for the person, and gives only the digest
//! of it. So no text goes over the line or into a log.
use super::{
    follow::{Followed, blocking},
    wire::{Question, Told},
};
use crate::http::{Caller, READS};
use anyhow::{Context, Result};
use aside::Mutex;
use axum::{Router, body::Body, extract::Request};
use clock::Instant;
use hyper::service::Service;
use node_wire::passing::Way;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};

/// One question after the other, for as long as the node lives.
const PAUSE: Duration = Duration::from_secs(60);
/// The same right after an installation, see `Main::shadow`.
const SHADOW: Duration = Duration::from_millis(250);
/// All pages, here and on the main.
const PAGES: Duration = Duration::from_secs(3600);
const SHADOW_PAGES: Duration = Duration::from_secs(300);
/// What changed without a notice is in the rows of a node after a minute. So
/// only an answer that stays another one is wrong.
const AGAIN: [u64; 3] = [2, 10, 75];
const PATIENCE: Duration = Duration::from_secs(120);

/// As the page reads. What an older page does not know is left out otherwise,
/// and then no difference in it would be seen.
const FIELDS: &str = "files,commands,muted,paused,drafts,clear,tree,changes,repository,extensions,pulls,selection,calls,forked,answers,trash_kept,trash_family,login_scope,update,handoff,delivery,agent,automatic,memory_notice,queue_lease,policy_revision,context_time,pause_mark,call_notes,call_rounds,order,review_model,senders,planner,sidebar,found_by,child_states,installs,stopping,call_asks";

#[derive(Clone, Default, serde::Serialize)]
pub(super) struct Counts {
    same: u64,
    /// Both refused it, as what is switched off.
    refused: u64,
    /// Both changed while they were asked.
    moved: u64,
    /// The same only after a while.
    late: u64,
    differs: u64,
    /// Whole rounds over all pages, here and on the main.
    pages: u64,
    pages_differ: u64,
}

/// The number of a state is taken at each reading, so it is always another one.
fn without_order(value: &mut Value) {
    match value {
        Value::Object(all) => {
            all.remove("order");
            all.values_mut().for_each(without_order);
        }
        Value::Array(all) => all.iter_mut().for_each(without_order),
        _ => {}
    }
}

/// The digest of an answer, as it is made from the ledger on this host.
/// The status is beside it: the same refusal on both is no answer that is the same.
pub(super) async fn digest(
    reads: &Router,
    person: &str,
    asked: &Question,
) -> Result<(u16, String)> {
    let mut request = Request::post(&asked.path)
        .header("content-type", "application/json")
        .header(READS, FIELDS)
        .body(Body::from(asked.body.to_string()))?;
    request.extensions_mut().insert(Caller::Person {
        subject: person.to_owned(),
    });
    let reads = hyper_util::service::TowerToHyperService::new(reads.clone());
    let answer = match reads.call(request).await {
        Ok(answer) => answer,
        Err(never) => match never {},
    };
    let status = answer.status().as_u16();
    let body = axum::body::to_bytes(answer.into_body(), 64 << 20).await?;
    let mut value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    without_order(&mut value);
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&value)?);
    Ok((status, format!("{:x}", hash.finalize())))
}

enum Found {
    Same,
    Refused,
    Moved,
    Differs,
}

pub(super) struct Checks {
    pub(super) followed: Arc<Followed>,
    pub(super) way: Way,
    pub(super) reads: Router,
    pub(super) person: String,
    pub(super) shadow: bool,
    pub(super) counts: Arc<Mutex<Counts>>,
}

impl Checks {
    fn count(&self, change: impl FnOnce(&mut Counts)) {
        change(&mut self.counts.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// Everything that a node answers for a session, and the list.
    async fn questions(&self) -> Result<Vec<Question>> {
        let own = self.followed.clone();
        let sessions = blocking(move || own.sessions()).await?;
        let command = |body: Value| Question {
            path: crate::PATH.into(),
            body,
        };
        let mut all = vec![command(json!({"tag":"list"}))];
        for session in sessions {
            for tag in ["history", "drafts"] {
                all.push(command(json!({"tag":tag,"session":session})));
            }
            all.push(Question {
                path: "/v1/transcript".into(),
                body: json!({"session":session}),
            });
        }
        Ok(all)
    }

    /// Both answers from the same position of the ledger, or none.
    async fn compare(&self, asked: &Question) -> Result<Found> {
        let answer = (self.way)
            .asks(super::READ_AT, serde_json::to_vec(asked)?, PATIENCE)
            .await?;
        let told: Told = serde_json::from_slice(&answer)?;
        let (own, until) = (&self.followed, Instant::now() + Duration::from_secs(3));
        while own.at() < told.at || own.notices.next() < told.order {
            if Instant::now() > until {
                return Ok(Found::Moved);
            }
            clock::sleep(Duration::from_millis(20)).await;
        }
        let here = digest(&self.reads, &self.person, asked).await?;
        Ok(
            match (own.at() == told.at, here == (told.status, told.digest)) {
                (false, _) => Found::Moved,
                (true, true) if told.status == 200 => Found::Same,
                (true, true) => Found::Refused,
                (true, false) => Found::Differs,
            },
        )
    }

    async fn question(&self, asked: &Question) -> Result<()> {
        let mut again = AGAIN.iter();
        let mut differed = false;
        loop {
            match self.compare(asked).await? {
                Found::Same => {
                    self.count(|c| if differed { c.late += 1 } else { c.same += 1 });
                    self.followed.says_the_same(true);
                    return Ok(());
                }
                Found::Refused => {
                    self.count(|c| c.refused += 1);
                    self.followed.says_the_same(true);
                    return Ok(());
                }
                Found::Moved if !differed => {
                    self.count(|c| c.moved += 1);
                    return Ok(());
                }
                Found::Moved => {}
                Found::Differs => differed = true,
            }
            let Some(wait) = again.next() else {
                let kind = asked.body["tag"].as_str().unwrap_or("transcript");
                eprintln!("The copy answers another thing than the main: {kind}");
                self.count(|c| c.differs += 1);
                self.followed.says_the_same(false);
                return Ok(());
            };
            clock::sleep(Duration::from_secs(*wait)).await;
        }
    }

    async fn pages(&self) -> Result<()> {
        let mut next = Some(1);
        while let Some(from) = next {
            let own = self.followed.clone();
            let same;
            (same, next) = blocking(move || own.pages(from)).await?;
            if !same {
                self.count(|c| c.pages_differ += 1);
                return Ok(());
            }
            clock::sleep(Duration::from_millis(5)).await;
        }
        let answer = self.way.asks(super::CHECK, Vec::new(), PATIENCE).await?;
        let same = serde_json::from_slice::<bool>(&answer).context("an answer")?;
        self.count(|c| {
            c.pages += 1;
            c.pages_differ += u64::from(!same);
        });
        if !same {
            // It knows no position now, so this copy compares with its next
            // question, and until then it may be wrong.
            eprintln!("The ledger of the main changed without a notice. The copy compares.");
            self.followed.compares();
        }
        Ok(())
    }

    pub(super) async fn run(self) {
        let (pause, pages) = match self.shadow {
            true => (SHADOW, SHADOW_PAGES),
            false => (PAUSE, PAGES),
        };
        // The pages soon after the start, and then seldom.
        let mut looked: Option<Instant> = None;
        loop {
            let Ok(all) = self.questions().await else {
                clock::sleep(PAUSE).await;
                continue;
            };
            for asked in all {
                clock::sleep(pause).await;
                if looked.is_none_or(|at| at.elapsed() >= pages) {
                    looked = Some(Instant::now());
                    // The line may be away. Then it is the turn of the next round.
                    let _ = self.pages().await;
                }
                let _ = self.question(&asked).await;
                while self.followed.differs() {
                    // Until the same question has the same answer on both.
                    clock::sleep(Duration::from_secs(5)).await;
                    let _ = self.question(&asked).await;
                }
            }
        }
    }
}
