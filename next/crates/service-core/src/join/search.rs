//! Find words in a whole conversation. The page holds only its newest part.
//! Nothing is indexed: a conversation is read backwards, in short reads so
//! that nobody else waits for the ledger, and for a limited time.
use super::{
    reads::{self, person, refused},
    *,
};
use axum::{
    Extension, Json,
    body::Bytes,
    http::{HeaderMap, StatusCode, header},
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
    /// The part of the text that is not searched yet, the newest piece first.
    pieces: Vec<String>,
    size: usize,
    /// The first match so far.
    hit: Option<String>,
    /// Its first frame so far. The page names a message by it.
    position: u64,
    person: bool,
    message: Option<String>,
    /// Who wrote it, if it stands in the place of a person's message.
    by: Option<FoundBy>,
}

impl Message {
    /// Takes the text before what is there. Never more than one part is held.
    fn take(&mut self, mut text: &str, wanted: &str) {
        while !text.is_empty() {
            if self.size >= LONG {
                self.search(wanted);
            }
            let mut from = text.len().saturating_sub(LONG - self.size.min(LONG - 4));
            while !text.is_char_boundary(from) {
                from += 1;
            }
            let piece = &text[from..];
            text = &text[..from];
            self.size += piece.len();
            self.pieces.push(piece.to_owned());
            if from > 0 {
                self.search(wanted);
            }
        }
    }
    /// Searches the part and keeps of it only what a match across its beginning
    /// can need.
    fn search(&mut self, wanted: &str) {
        self.pieces.reverse();
        let text = std::mem::take(&mut self.pieces).concat();
        self.hit = excerpt(&text, wanted).or(self.hit.take());
        let mut edge = String::new();
        let mut signs = 0;
        for sign in text.chars() {
            if signs == wanted.chars().count() {
                break;
            }
            if !sign.is_whitespace() {
                edge.push(sign);
            } else if !edge.ends_with(' ') {
                edge.push(' ');
            } else {
                continue;
            }
            signs += 1;
        }
        self.size = edge.len();
        self.pieces.push(edge);
    }
}

/// Two keyed reads for each message of a person, at most PART in one transaction.
fn writer(prompt: Option<&str>) -> Option<FoundBy> {
    let prompt = prompt?;
    if prompt.starts_with("notice:") {
        Some(FoundBy::Notice)
    } else {
        control::is_message(&command(prompt)).then_some(FoundBy::Session)
    }
}

/// Capitals and the kind of space make no difference, as in the page.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The words around the first match, at most 200 signs.
fn excerpt(text: &str, wanted: &str) -> Option<String> {
    let text = plain(text);
    let small = |sign: char| sign.to_lowercase();
    let at = text
        .chars()
        .flat_map(small)
        .collect::<String>()
        .find(wanted)?;
    // Lower case can be longer than the sign itself.
    let mut end = 0;
    let sign = text.chars().position(|sign| {
        end += small(sign).map(char::len_utf8).sum::<usize>();
        end > at
    })?;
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

pub(super) struct Search {
    wanted: String,
    open: Option<Message>,
    pub(super) found: Vec<FoundMessage>,
    /// Everything from here on has been searched.
    before: u64,
    /// Where the next read begins. An open message lies between the two.
    next: u64,
    pub(super) end: bool,
    /// Where the conversation was last cleared. Nothing before it is told.
    floor: u64,
}

impl Search {
    pub(super) fn new(q: &TranscriptSearch) -> Self {
        let before = q.before.unwrap_or(crate::MAX_COUNT);
        Self {
            wanted: plain(&q.text).to_lowercase(),
            open: None,
            found: vec![],
            before,
            next: before,
            end: false,
            floor: 0,
        }
    }
    fn close(&mut self) {
        if let Some(mut m) = self.open.take() {
            m.search(&self.wanted);
            if let Some(text) = m.hit {
                self.found.push(FoundMessage {
                    position: m.position,
                    person: m.person && m.by.is_none(),
                    by: m.by,
                    text,
                });
            }
            self.before = m.position;
        }
    }
    fn full(&self) -> bool {
        self.found.len() == FOUND
    }
    /// The questions of one search and the reads of one question are apart. In
    /// between the conversation can be cleared or deleted for good.
    pub(super) fn read(&mut self, tx: &Transaction<'_>, session: &str) -> Result<()> {
        // What a copy still shows of a deleted source is no conversation.
        Joined::registration_in(tx, session)?.context("unknown session")?;
        let floor = tx.query_row(
            "SELECT coalesce(max(position),0) FROM service_frames
 WHERE session=? AND epoch>='cleared:' AND epoch<'cleared;'",
            [session],
            |r| r.get(0),
        )?;
        if floor > self.floor {
            self.floor = floor;
            self.found.retain(|hit| hit.position > floor);
            if self.open.as_ref().is_some_and(|m| m.position < floor) {
                self.open = None;
            }
        }
        let mut stmt = tx.prepare_cached(
            "SELECT f.position,e.frame,f.epoch,f.seq FROM service_frames f
 JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=? AND f.position>=? AND f.position<? ORDER BY f.position DESC LIMIT ?",
        )?;
        let mut rows = stmt.query((session, self.floor, self.next, PART))?;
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
                    let same = self
                        .open
                        .as_ref()
                        .is_some_and(|m| m.person == person && !person && m.message == message);
                    if !same {
                        self.close();
                        if self.full() {
                            return Ok(());
                        }
                    }
                    let by = if same || !person {
                        None
                    } else {
                        let epoch = r.get_ref(2)?.as_str()?;
                        let frame = r.get_ref(1)?.as_str()?;
                        writer(reads::prompt(tx, session, epoch, r.get(3)?, frame)?.as_deref())
                    };
                    let open = self.open.get_or_insert_with(|| Message {
                        person,
                        message,
                        by,
                        ..Message::default()
                    });
                    open.take(&text, &self.wanted);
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
                Part::Unseen if self.open.is_none() => self.before = position,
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
        headers: HeaderMap,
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
                // A message that is only half read is read again next time. One
                // that is longer than this time is read to its beginning.
                if start.elapsed() > TIME && search.before != q.before.unwrap_or(crate::MAX_COUNT) {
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
            Ok(Ok(mut result)) => {
                // An older page refuses a field it does not know.
                if !crate::http::reads(&headers, "found_by") {
                    for hit in &mut result.found {
                        hit.by = None;
                    }
                }
                ([(header::CACHE_CONTROL, "no-store")], Json(result)).into_response()
            }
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
    fn a_long_message_is_searched_in_parts_without_a_seam() {
        let whole = format!(
            "{}Pelican  Island{}",
            "é ".repeat(LONG),
            "x".repeat(LONG + 7)
        );
        let at = whole.find("Pelican").unwrap();
        let cuts = [
            at - 1,
            at,
            at + 3,
            at + 7,
            at + 8,
            at + 9,
            at + 12,
            whole.len(),
        ];
        let check = |cut| {
            // Backwards, once in two halves and once in small chunks.
            for step in [LONG * 4, 65_536] {
                let mut m = Message::default();
                let mut largest = 0;
                for half in [&whole[cut..], &whole[..cut]] {
                    let mut end = half.len();
                    while end > 0 {
                        let mut from = end.saturating_sub(step);
                        while !half.is_char_boundary(from) {
                            from += 1;
                        }
                        m.take(&half[from..end], "pelican island");
                        m.take("", "pelican island");
                        largest = largest.max(m.pieces.iter().map(String::len).sum());
                        end = from;
                    }
                }
                m.search("pelican island");
                assert!(m.hit.unwrap().contains("Pelican Island"), "{cut} {step}");
                assert!(largest <= LONG + 64, "{largest}");
            }
        };
        // All divisions use the same immutable text, each with its own Message.
        std::thread::scope(|scope| {
            for pair in cuts.chunks(2) {
                scope.spawn(|| pair.iter().copied().for_each(check));
            }
        });

        // Force the match across the internal LONG boundary too, independent
        // of how the caller divides the input frames.
        let mut m = Message::default();
        let suffix = "can  Island";
        m.take(&"x".repeat(LONG - suffix.len()), "pelican island");
        m.take(suffix, "pelican island");
        m.take("Peli", "pelican island");
        m.search("pelican island");
        assert!(m.hit.unwrap().contains("Pelican Island"));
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
