//! Find words in a whole conversation. The page holds only its newest part.
//! Nothing is indexed: a conversation is read backwards, in short reads so
//! that nobody else waits for the ledger, and for a limited time.
use super::{
    reads::{person, refused},
    *,
};
use axum::{
    Extension, Json,
    body::Bytes,
    http::{StatusCode, header},
    response::{IntoResponse, Response as Reply},
};
use rusqlite::Transaction;
use serde::Deserialize;
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

const FOUND: usize = 30;
/// Frames of one read, and how long one question may take.
const PART: u32 = 256;
const TIME: Duration = Duration::from_millis(1500);
/// Longer texts are searched in pieces.
const LONG: usize = 1 << 20;

#[derive(Deserialize)]
struct Outer<'a> {
    #[serde(borrow)]
    frame: Inner<'a>,
}
#[derive(Deserialize)]
struct Inner<'a> {
    #[serde(borrow)]
    event: Kind<'a>,
}
#[derive(Deserialize)]
struct Kind<'a> {
    #[serde(borrow)]
    event: Cow<'a, str>,
    #[serde(borrow)]
    update: Option<Update<'a>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update<'a> {
    #[serde(borrow)]
    session_update: Cow<'a, str>,
    #[serde(borrow, default)]
    message_id: Option<Cow<'a, str>>,
}

enum Part {
    /// Said by the person, or by the agent as part of the named message.
    Said {
        person: bool,
        message: Option<String>,
        text: String,
    },
    /// Shown between two messages.
    Between,
    /// Nothing before this one is shown any more.
    Cleared,
    Unseen,
}

fn part(frame: &str) -> Part {
    let Ok(Outer { frame: inner }) = serde_json::from_str::<Outer<'_>>(frame) else {
        return Part::Between;
    };
    match (&*inner.event.event, inner.event.update) {
        ("turn_started" | "turn_ended" | "permission_request", _) => Part::Between,
        ("update", Some(update)) => match &*update.session_update {
            kind @ ("user_message_chunk" | "agent_message_chunk") => {
                let text = serde_json::from_str::<Value>(frame)
                    .ok()
                    .and_then(|v| {
                        v.pointer("/frame/event/update/content/text")?
                            .as_str()
                            .map(str::to_owned)
                    })
                    .unwrap_or_default();
                Part::Said {
                    person: kind == "user_message_chunk",
                    message: update.message_id.map(Cow::into_owned),
                    text,
                }
            }
            "context_cleared" => Part::Cleared,
            "tool_call" | "agent_thought_chunk" | "cowboy_subagent" => Part::Between,
            _ => Part::Unseen,
        },
        _ => Part::Unseen,
    }
}

/// A message while it is read backwards.
#[derive(Default)]
struct Message {
    pieces: Vec<String>,
    size: usize,
    /// Its first frame so far. The page names a message by it.
    position: u64,
    person: bool,
    message: Option<String>,
}

/// Capitals and the kind of space make no difference, as in the page.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The words around the first match, at most 200 signs.
fn excerpt(text: &str, wanted: &str) -> Option<String> {
    let text = plain(text);
    let mut lower = String::with_capacity(text.len());
    // Lower case can be longer than the sign itself.
    let mut starts = Vec::new();
    for (n, sign) in text.chars().enumerate() {
        for small in sign.to_lowercase() {
            starts.push((lower.len(), n));
            lower.push(small);
        }
    }
    let at = lower.find(wanted)?;
    let sign = starts[starts.partition_point(|(byte, _)| *byte <= at) - 1].1;
    let first = sign.saturating_sub(60);
    let mut out: String = text.chars().skip(first).take(200).collect();
    if first > 0 {
        out.insert(0, '…');
    }
    if text.chars().nth(first + 200).is_some() {
        out.push('…');
    }
    Some(out)
}

struct Search {
    wanted: String,
    open: Option<Message>,
    found: Vec<FoundMessage>,
    /// Everything from here on has been searched.
    before: u64,
    /// Where the next read begins. An open message lies between the two.
    next: u64,
    end: bool,
}

impl Search {
    fn new(q: &TranscriptSearch) -> Self {
        let before = q.before.unwrap_or(crate::MAX_COUNT);
        Self {
            wanted: plain(&q.text).to_lowercase(),
            open: None,
            found: vec![],
            before,
            next: before,
            end: false,
        }
    }
    fn close(&mut self) {
        if let Some(mut m) = self.open.take() {
            m.pieces.reverse();
            if let Some(text) = excerpt(&m.pieces.concat(), &self.wanted) {
                self.found.push(FoundMessage {
                    position: m.position,
                    person: m.person,
                    text,
                });
            }
            self.before = m.position;
        }
    }
    fn full(&self) -> bool {
        self.found.len() == FOUND
    }
    fn read(&mut self, tx: &Transaction<'_>, session: &str) -> Result<()> {
        let mut stmt = tx.prepare_cached(
            "SELECT f.position,e.frame FROM service_frames f
 JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=? AND f.position<? ORDER BY f.position DESC LIMIT ?",
        )?;
        let mut rows = stmt.query((session, self.next, PART))?;
        let mut count = 0;
        while let Some(r) = rows.next()? {
            count += 1;
            let position: u64 = r.get(0)?;
            match part(r.get_ref(1)?.as_str()?) {
                Part::Said {
                    person,
                    message,
                    text,
                } => {
                    let same = self.open.as_ref().is_some_and(|m| {
                        m.person == person && !person && m.message == message && m.size < LONG
                    });
                    if !same {
                        self.close();
                        if self.full() {
                            return Ok(());
                        }
                    }
                    let open = self.open.get_or_insert_with(|| Message {
                        person,
                        message,
                        ..Message::default()
                    });
                    open.size += text.len();
                    open.pieces.push(text);
                    open.position = position;
                }
                kind @ (Part::Between | Part::Cleared) => {
                    self.close();
                    self.before = position;
                    self.end = matches!(kind, Part::Cleared);
                    if self.end || self.full() {
                        return Ok(());
                    }
                }
                Part::Unseen => {}
            }
            self.next = position;
        }
        if count < PART {
            self.close();
            self.end = true;
        }
        Ok(())
    }
}

impl Joined {
    pub(super) async fn search(
        self,
        identity: Option<Extension<Caller>>,
        slot: Option<Extension<Arc<tokio::sync::OwnedSemaphorePermit>>>,
        body: Bytes,
    ) -> Reply {
        if !person(identity.clone()) {
            return refused(StatusCode::FORBIDDEN, "person required");
        }
        if !self.offers.transcript_search {
            return refused(StatusCode::NOT_FOUND, "not offered");
        }
        let Ok(q) = serde_json::from_slice::<TranscriptSearch>(&body) else {
            return refused(StatusCode::UNPROCESSABLE_ENTITY, "invalid search");
        };
        let result = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let start = Instant::now();
            let mut search = Search::new(&q);
            loop {
                self.check_read(identity.as_deref(), &q.session)?;
                self.read_open(&q.session, |tx| search.read(tx, &q.session))?;
                if search.end || search.full() {
                    break;
                }
                if start.elapsed() > TIME {
                    // A message that is only half read is read again next time,
                    // unless it is all that this time was enough for.
                    if search.before == q.before.unwrap_or(crate::MAX_COUNT) {
                        search.close();
                    }
                    break;
                }
            }
            Ok::<_, anyhow::Error>(SearchResult {
                before: (!search.end).then_some(search.before),
                found: search.found,
            })
        })
        .await;
        match result {
            Ok(Ok(result)) => ([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response(),
            _ => refused(StatusCode::CONFLICT, "session transcript unavailable"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(update: Value) -> String {
        json!({"type":"runtime","frame":{"type":"worker_event","session_id":"n-0","runtime_seq":1,
            "event":{"event":"update","update":update}}})
        .to_string()
    }

    #[test]
    fn an_excerpt_shows_the_words_around_the_match() {
        assert_eq!(
            excerpt("Ein  GROSSER\n Pelikan", "grosser pel").unwrap(),
            "Ein GROSSER Pelikan"
        );
        assert_eq!(excerpt("one", "two"), None);
        // This capital has a small form of two signs.
        let text = format!("{}İ needle {}", "é".repeat(90), "x".repeat(400));
        let out = excerpt(&text, "needle").unwrap();
        assert!(out.contains("İ needle x") && out.starts_with('…') && out.ends_with('…'));
        assert_eq!(out.chars().count(), 202);
        assert!(out.len() <= 512);
    }

    #[test]
    fn only_words_that_are_shown_count() {
        let said = |kind: &str, text: &str| {
            part(&frame(
                json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}),
            ))
        };
        assert!(matches!(
            said("agent_message_chunk", "a"),
            Part::Said { person: false, .. }
        ));
        assert!(matches!(
            said("user_message_chunk", "a"),
            Part::Said { person: true, .. }
        ));
        assert!(matches!(said("agent_thought_chunk", "a"), Part::Between));
        assert!(matches!(
            part(&frame(
                json!({"sessionUpdate":"tool_call","title":"a","content":[{"x":1}]})
            )),
            Part::Between
        ));
        assert!(matches!(
            part(&frame(json!({"sessionUpdate":"context_cleared","at":1}))),
            Part::Cleared
        ));
        assert!(matches!(
            part(&frame(
                json!({"sessionUpdate":"tool_call_update","content":"needle"})
            )),
            Part::Unseen
        ));
    }
}
