//! Person-only GUI reads. The actor sequence counts decisions only. Keep a
//! separate append order for all applied frames, including link-only updates.
use super::*;
use axum::{
    Extension, Json, Router,
    body::{Body, Bytes},
    http::{StatusCode, header},
    response::{IntoResponse, Response as Reply},
    routing::post,
};
use futures_util::{StreamExt, stream};
use rusqlite::{OptionalExtension, Transaction};
use tokio::{sync::watch, time::Duration};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS service_frames(
 session TEXT, position INTEGER CHECK(position BETWEEN 1 AND 9007199254740991),
 epoch TEXT,seq INTEGER,changed INTEGER NOT NULL,kind TEXT,
 PRIMARY KEY(session,position),UNIQUE(session,epoch,seq)) STRICT, WITHOUT ROWID;
 CREATE INDEX IF NOT EXISTS service_frame_kind ON service_frames(session,kind,position) WHERE kind IS NOT NULL;
 CREATE INDEX IF NOT EXISTS service_prompt_range ON service_begin(session,worker,position);
 CREATE TABLE IF NOT EXISTS service_creation_titles(session TEXT PRIMARY KEY,digest BLOB NOT NULL) STRICT;
 CREATE TABLE IF NOT EXISTS service_activity(session TEXT PRIMARY KEY,created INTEGER NOT NULL,changed INTEGER NOT NULL,title TEXT NOT NULL) STRICT;
 -- Older releases have no GUI positions. Fill only unindexed tails on
 -- upgrade or return, preserving every position already handed out.
 WITH tails AS (
 SELECT s.session,s.epoch,s.ordinal,h.applied,
 coalesce((SELECT max(seq) FROM service_frames f WHERE f.session=s.session AND f.epoch=s.epoch),0) AS previous
 FROM transcript_streams s JOIN transcript_heads h USING(session,epoch)),
 missing AS (
 SELECT t.session,t.epoch,e.seq,
 CASE WHEN json_valid(e.frame) THEN json_extract(e.frame,'$.frame.event.event') END AS kind,
 row_number() OVER(PARTITION BY t.session ORDER BY t.ordinal,e.seq) AS n
 FROM tails t CROSS JOIN transcript_events e ON e.session=t.session AND e.epoch=t.epoch AND e.seq>t.previous AND e.seq<=t.applied WHERE t.previous<t.applied),
 bases AS MATERIALIZED (SELECT DISTINCT session,coalesce((SELECT max(position) FROM service_frames f WHERE f.session=m.session),0) AS base FROM missing m)
 INSERT INTO service_frames SELECT session,base+n,epoch,seq,0,
 CASE WHEN kind IN ('context_usage','config_options','error') THEN kind END FROM missing JOIN bases USING(session);")?;
    Ok(())
}

pub(super) fn index(
    tx: &Transaction<'_>,
    session: &str,
    worker: &str,
    seq: u64,
    now: u64,
) -> Result<()> {
    tx.execute("INSERT INTO service_frames
        SELECT ?1,(SELECT coalesce(max(position),0)+1 FROM service_frames WHERE session=?1),?2,?3,?4,
        CASE WHEN json_valid(frame) THEN CASE json_extract(frame,'$.frame.event.event')
          WHEN 'context_usage' THEN 'context_usage' WHEN 'config_options' THEN 'config_options'
          WHEN 'error' THEN 'error'
          WHEN 'update' THEN CASE json_extract(frame,'$.frame.event.update.sessionUpdate')
            WHEN 'available_commands_update' THEN 'available_commands'
            WHEN 'cowboy_worker_task_report' THEN 'worker_tasks'
            WHEN 'compaction_update' THEN 'compaction' END END END
        FROM transcript_events WHERE session=?1 AND epoch=?2 AND seq=?3",
        (session,worker,seq,now))?;
    activity::index(tx, session, worker, seq)?;
    observations::index(tx, session, worker, seq)?;
    Ok(())
}
pub(super) fn advance(
    tx: &Transaction<'_>,
    session: &str,
    worker: &str,
    e: &transcript::Event,
    now: u64,
) -> Result<()> {
    transcript::Stream::new(session, worker)?.advance(tx, e)?;
    index(tx, session, worker, e.sequence(), now)
}

// The Machine cmid may be a digest. Only native turn evidence can name
// the accepted operation. Never label an assistant or tool frame.
pub(super) fn prompt(
    tx: &Transaction<'_>,
    session: &str,
    epoch: &str,
    seq: u64,
    frame: &str,
) -> Result<Option<String>> {
    if !frame.contains("user_message_chunk") && !frame.contains("\\u") {
        return Ok(None);
    }
    let Ok(raw) = serde_json::from_str::<Value>(frame) else {
        return Ok(None);
    };
    let event = &raw["frame"]["event"];
    if event["event"] != "update" || event["update"]["sessionUpdate"] != "user_message_chunk" {
        return Ok(None);
    }
    if let Some(id) = event["cmid"].as_str().filter(|id| id.starts_with("steer:")) {
        return Ok(tx.query_row("SELECT operation FROM service_steers WHERE session=? AND worker=? AND effect=? AND state!='waiting'",(session,epoch,id),|r|r.get(0)).optional()?);
    }
    let op:Option<String>=tx.query_row("SELECT o.id FROM service_begin b JOIN service_ops o ON o.session=b.session AND o.attempt=b.attempt
 LEFT JOIN service_end e ON e.session=b.session AND e.worker=b.worker AND e.attempt=b.attempt
 WHERE b.session=?1 AND b.worker=?2 AND b.position<=?3 AND (e.position IS NULL OR e.position>=?3) AND (?4 IS NULL OR b.attempt=?4)
 ORDER BY b.position DESC LIMIT 1",(session,epoch,seq,event["cmid"].as_str()),|r|r.get(0)).optional()?;
    Ok(op.and_then(|id| id.strip_prefix("command:").map(str::to_owned)))
}

// The worker cannot author the service's interactive notice metadata.
// An agent chooses how deep its values are, so a stored event can be beyond
// this reader. Its text could then still hold such metadata: show a notice in
// its place, and keep every other event readable.
fn worker_frame(session: &str, raw: String) -> Result<String> {
    if !raw.contains("widget") && !raw.contains(r"\u") {
        return Ok(raw);
    }
    let Ok(mut value) = serde_json::from_str::<Value>(&raw) else {
        return Ok(json!({"type":"runtime","frame":{"type":"worker_event","session_id":session,
            "event":{"event":"update","update":{"sessionUpdate":"notice","title":"This event cannot be shown","severity":"warning"}}}})
        .to_string());
    };
    if let Some(meta) = value
        .pointer_mut("/frame/event/update/_cowboy")
        .and_then(Value::as_object_mut)
        && meta.remove("widget").is_some()
    {
        return Ok(value.to_string());
    }
    Ok(raw)
}

pub(super) fn transcript_page(
    tx: &Transaction<'_>,
    q: &TranscriptAsk,
    answers: bool,
) -> Result<Transcript> {
    let last: u64 = tx.query_row(
        "SELECT coalesce(max(position),0) FROM service_frames WHERE session=?",
        [&q.session],
        |r| r.get(0),
    )?;
    let backwards = q.after.is_none();
    let order = if backwards { "DESC" } else { "ASC" };
    let mut stmt = tx.prepare(&format!(
        "SELECT f.position,f.epoch,f.seq,e.frame,f.kind='presentation' FROM service_frames f
 LEFT JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=? AND f.position>? AND f.position<? ORDER BY f.position {order} LIMIT ?"
    ))?;
    let mut rows = stmt.query((
        &q.session,
        q.after.unwrap_or(0),
        q.before.unwrap_or(last + 1),
        q.limit.unwrap_or(128),
    ))?;
    let mut events = Vec::new();
    let mut bytes = 128;
    while let Some(r) = rows.next()? {
        // Service cards have their own GUI position but no worker event.
        // Never infer card authority from the bytes of a worker frame.
        let position: u64 = r.get(0)?;
        let (frame, card) = if r.get::<_, Option<bool>>(4)? == Some(true) {
            if let Some(id) = r.get_ref(1)?.as_str()?.strip_prefix("widget:") {
                (
                    super::widgets::frame(tx, &q.session, id, position, r.get(2)?)?,
                    None,
                )
            } else if let Some(id) = r.get_ref(1)?.as_str()?.strip_prefix("call:") {
                (super::calls::anchor(tx, &q.session, id)?, None)
            } else {
                let meta: Option<String> = tx
                    .query_row(
                        "SELECT p.metadata FROM presented_files f JOIN message_pins p ON p.session=f.session
                 AND p.id=iif(instr(f.id,'/'),substr(f.id,1,instr(f.id,'/')-1),f.id)
                 WHERE f.session=? AND f.position=?",
                        (&q.session, position),
                        |r| r.get(0),
                    )
                    .optional()?;
                let mut card = meta
                    .map(|m| serde_json::from_str::<PinMeta>(&m))
                    .transpose()?;
                // The card of an earlier version opens the newest one.
                if let Some(card) = &mut card {
                    (card.first, card.last) = (position, position);
                }
                let frame=json!({"type":"runtime","frame":{"type":"worker_event","session_id":q.session,"event":{"event":"presentation"}}}).to_string();
                (frame, card)
            }
        } else {
            (worker_frame(&q.session, r.get(3)?)?, None)
        };
        let prompt = prompt(tx, &q.session, r.get_ref(1)?.as_str()?, r.get(2)?, &frame)?;
        let event = Event {
            position,
            card,
            answer: if answers {
                form::confirmed(tx, &q.session, r.get_ref(1)?.as_str()?, &frame)?
            } else {
                None
            },
            prompt,
            frame,
        };
        bytes += serde_json::to_vec(&event)?.len() + 1;
        // A single legal Machine frame can exceed the normal page budget.
        if !events.is_empty() && bytes > crate::MAX_RESPONSE {
            break;
        }
        events.push(event);
    }
    if backwards {
        events.reverse();
    }
    Ok(Transcript {
        first: u64::from(last != 0),
        last,
        events,
    })
}

// Backward reads already allow a short contiguous suffix (the byte cap).
// Leave a cut reply behind the cursor when a newer exchange fits. Never
// trim through a tool, a permission, or an unknown event. A page consisting
// of just one long reply must still advance by its full frame budget.
fn align_reply(page: &mut Transcript) {
    if page.events.first().is_none_or(|e| e.position <= page.first) {
        return;
    }
    let mut prompt_at = None;
    for (i, event) in page.events.iter().enumerate() {
        if event.frame.len() > 4096 {
            return;
        }
        let Ok(raw) = serde_json::from_str::<Value>(&event.frame) else {
            return;
        };
        let data = &raw["frame"]["event"];
        match (
            data["event"].as_str(),
            data["update"]["sessionUpdate"].as_str(),
        ) {
            (Some("update"), Some("agent_message_chunk")) => {
                if let Some(start) = prompt_at {
                    page.events.drain(..start);
                    return;
                }
            }
            (Some("turn_ended"), _) if i > 0 && prompt_at.is_none() => {}
            (Some("update"), Some("user_message_chunk")) if i > 0 => {
                prompt_at.get_or_insert(i);
            }
            _ => return,
        }
    }
}

#[test]
fn reply_boundary_leaves_the_entire_prefix_for_the_next_read() {
    let mut page = Transcript {
        first: 1,
        last: 7,
        events: [
            "agent_message_chunk",
            "agent_message_chunk",
            "user_message_chunk",
            "agent_message_chunk",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, kind)| Event {
            position: index as u64 + 4,
            card: None,
            prompt: None,
            answer: None,
            frame: json!({"frame":{"event":{"event":"update","update":{"sessionUpdate":kind}}}})
                .to_string(),
        })
        .collect(),
    };
    let mut long = page.clone();
    long.events.truncate(2);
    align_reply(&mut long);
    assert_eq!(long.events.len(), 2);
    align_reply(&mut page);
    assert_eq!(page.events[0].position, 6);
    assert_eq!(page.events.len(), 2);
}

// Only a hint. Read and authorize the normal tail, including mutable answers
// and pins. Omit an overlap only after checking its exact bytes on this read.
fn tail_bytes(
    tx: &Transaction<'_>,
    q: &TranscriptAsk,
    answers: bool,
    hint: Option<&str>,
    runs: bool,
    opening: Option<u64>,
) -> Result<Vec<u8>> {
    // Only the unhinted phone opening can negotiate extra frames.
    let wide = opening.is_some()
        && runs
        && hint.is_none()
        && q.limit == Some(32)
        && q.before.is_none()
        && q.after.is_none();
    let mut page = if wide {
        transcript_page(
            tx,
            &TranscriptAsk {
                session: q.session.clone(),
                before: None,
                after: None,
                limit: opening,
            },
            answers,
        )?
    } else {
        transcript_page(tx, q, answers)?
    };
    if wide
        && opening == Some(160)
        && let Some(bytes) = phone_screen(&mut page)
    {
        return Ok(bytes);
    }
    if wide && let Some(bytes) = complete_opening(&mut page) {
        return Ok(bytes);
    }
    if q.after.is_none() {
        align_reply(&mut page);
    }
    if q.before.is_none()
        && q.after.is_none()
        && let Some((range, digest)) = hint.and_then(|s| s.split_once(':'))
        && let Some((start, end)) = range.split_once('-')
        && let (Ok(start), Ok(end)) = (start.parse::<u64>(), end.parse::<u64>())
        && start > 0
        && start <= end
        && end <= page.last
        && end - start < 128
        && let Some(first) = page.events.first().map(|e| e.position)
        && start <= first
        && first <= end
    {
        use sha2::{Digest, Sha256};
        let take = page.events.partition_point(|e| e.position <= end);
        // New frames can have pushed the beginning out of the window.
        let previous;
        let prefix = if start == first {
            &page.events[..take]
        } else {
            previous = transcript_page(
                tx,
                &TranscriptAsk {
                    session: q.session.clone(),
                    after: Some(start - 1),
                    before: None,
                    limit: Some(end - start + 1),
                },
                answers,
            )?;
            &previous.events[..]
        };
        if prefix.len() as u64 == end - start + 1
            && format!("{:x}", Sha256::digest(serde_json::to_vec(prefix)?)) == digest
        {
            // Even a partial hit becomes the next saved tail. Keep Event's
            // wire order for the suffix as well as the hashed prefix.
            #[derive(serde::Serialize)]
            struct Overlap<'a> {
                events: &'a [Event],
                first: u64,
                last: u64,
                reuse: usize,
            }
            return Ok(serde_json::to_vec(&Overlap {
                events: &page.events[take..],
                first: page.first,
                last: page.last,
                reuse: take,
            })?);
        }
    }
    if runs
        && q.after.is_none()
        && let Some(bytes) = text_runs(&page)
    {
        return Ok(bytes);
    }
    Ok(serde_json::to_vec(&page)?)
}

// 13 short exchanges give the 736px phone reader at least 1.5 screens
// even when each prompt has its own receipt (about 89px per pair).
fn phone_screen(page: &mut Transcript) -> Option<Vec<u8>> {
    let mut starts = Vec::new();
    let mut in_prompt = false;
    let mut ended = false;
    for (i, event) in page.events.iter().enumerate() {
        let raw = (event.frame.len() <= 4096
            && (event.frame.contains("user_message_chunk") || event.frame.contains("turn_ended")))
        .then(|| serde_json::from_str::<Value>(&event.frame).ok())
        .flatten();
        let prompt = raw.as_ref().is_some_and(|v| {
            v["frame"]["event"]["update"]["sessionUpdate"] == "user_message_chunk"
        });
        if prompt && !in_prompt && (i > 0 || event.position == page.first) {
            // The adapter needs the phase edge preceding a turn_started.
            // Include it so priorEdges never needs to guess or reread it.
            starts.push(i - usize::from(ended));
        }
        in_prompt = prompt;
        ended = raw.is_some_and(|v| v["frame"]["event"]["event"] == "turn_ended");
    }
    if starts.len() >= 3 {
        for count in [13, 11] {
            let start = starts[starts.len().saturating_sub(count)];
            let events = &page.events[start..];
            if events.len() <= 32 {
                break;
            }
            if events.iter().all(|e| {
                e.frame.len() <= 4096
                    && e.card.is_none()
                    && e.answer.is_none()
                    && e.prompt.as_ref().is_none_or(|id| id.len() <= 512)
            }) && let Some(bytes) = screen_bytes(page, events)
                && bytes.len() <= 12 * 1024
            {
                return Some(bytes);
            }
            if starts.len() <= 11 {
                break;
            }
        }
    }
    // Reuse the normal completion path without a second database read.
    page.events.drain(..page.events.len().saturating_sub(64));
    None
}

// Keep each packet within the existing 128-event contract. The page checks
// both packets and their joint continuity before publishing either of them.
fn screen_bytes(page: &Transcript, events: &[Event]) -> Option<Vec<u8>> {
    #[derive(serde::Serialize)]
    struct Screen {
        screen: [Packet; 2],
    }
    let packet = |rows: &[Event]| {
        let part = Transcript {
            first: page.first,
            last: page.last,
            events: rows.to_vec(),
        };
        run_parts(&part, true).unwrap_or(Packet::Plain(part))
    };
    if events.len() <= 128 {
        return serde_json::to_vec(&packet(events)).ok();
    }
    let (older, latest) = events.split_at(events.len() - 128);
    serde_json::to_vec(&Screen {
        screen: [packet(older), packet(latest)],
    })
    .ok()
}

fn complete_opening(page: &mut Transcript) -> Option<Vec<u8>> {
    align_reply(page);
    if page.events.len() <= 32 {
        return None;
    }
    // Longer single answers, tools and expensive pages keep the original
    // phone budget. The next cursor still names the first returned event.
    if let Some(first) = page.events.first()
        && first.frame.len() <= 4096
        && let Ok(raw) = serde_json::from_str::<Value>(&first.frame)
        && raw["frame"]["event"]["update"]["sessionUpdate"] == "user_message_chunk"
        && let Some(bytes) = text_runs(page)
        && bytes.len() <= 12 * 1024
    {
        return Some(bytes);
    }
    page.events.drain(..page.events.len() - 32);
    None
}

// Factor out only the identical framing of consecutive plain text chunks.
// Store the original JSON string literals verbatim. No text is compared,
// compressed with another message, or used to infer a missing position.
#[derive(PartialEq)]
struct Shell<'a> {
    left: &'a str,
    middle: &'a str,
    right: &'a str,
    text_first: bool,
}

fn piece(event: &Event) -> Option<(Shell<'_>, u64, &str)> {
    let raw = &event.frame;
    if raw.len() > 4096 || event.card.is_some() || event.answer.is_some() || event.prompt.is_some()
    {
        return None;
    }
    let parsed = serde_json::from_str::<Value>(raw).ok()?;
    let update = &parsed["frame"]["event"]["update"];
    if update["sessionUpdate"] != "agent_message_chunk" || update["content"]["type"] != "text" {
        return None;
    }
    let text = serde_json::to_string(update["content"]["text"].as_str()?).ok()?;
    let seq = parsed["frame"]["runtime_seq"].as_u64()?;
    let number = seq.to_string();
    let t = raw.find("\"text\":")? + "\"text\":".len();
    let n = raw.find("\"runtime_seq\":")? + "\"runtime_seq\":".len();
    let literal = raw.get(t..t + text.len())?;
    if literal != text || !raw.get(n..)?.starts_with(&number) || seq > 9007199254740991 {
        return None;
    }
    let (a, b, c, d) = if t < n {
        (t, t + text.len(), n, n + number.len())
    } else {
        (n, n + number.len(), t, t + text.len())
    };
    Some((
        Shell {
            left: raw.get(..a)?,
            middle: raw.get(b..c)?,
            right: raw.get(d..)?,
            text_first: t < n,
        },
        seq,
        literal,
    ))
}

fn text_runs(page: &Transcript) -> Option<Vec<u8>> {
    serde_json::to_vec(&run_parts(page, false)?).ok()
}

// Only the fixed worker envelope, ending before the sequence and event.
// Never compare message bodies or depend on the order of stored JSON keys.
fn worker_prefix(page: &Transcript) -> Option<&str> {
    let raw = &page.events.first()?.frame;
    let key = "\"runtime_seq\":";
    let prefix = raw.get(..raw.find(key)? + key.len())?;
    (prefix.len() <= 512
        && prefix.contains("\"type\":\"worker_event\"")
        && !prefix.contains("\"event\":")
        && page.events.iter().all(|e| e.frame.starts_with(prefix)))
    .then_some(prefix)
}

// Page 36 hashes JSON.stringify(events). Passing an Event through Value
// sorts its keys and breaks that digest, even when the frame is identical.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum Part {
    Literal(Box<Event>),
    Run(Value),
}

#[derive(serde::Serialize)]
#[serde(untagged)]
enum Packet {
    Plain(Transcript),
    Packed {
        first: u64,
        last: u64,
        pieces: Vec<Part>,
        #[serde(skip_serializing_if = "Option::is_none")]
        worker: Option<String>,
    },
}

fn run_parts(page: &Transcript, screen: bool) -> Option<Packet> {
    // Never duplicate a large image or tool response to try a text saving.
    if page.events.len() < 2 || page.events.iter().any(|event| event.frame.len() > 4096) {
        return None;
    }
    let mut events = page.events.as_slice();
    let mut pieces = Vec::new();
    let prefix = if screen { worker_prefix(page) } else { None };
    let mut saved = prefix.is_some();
    let prefix = prefix.unwrap_or_default();
    while let Some((first, rest)) = events.split_first() {
        events = rest;
        if let Some((shell, seq, text)) = piece(first) {
            let mut texts = vec![text];
            while let Some((event, tail)) = events.split_first() {
                let Some((other, n, t)) = piece(event) else {
                    break;
                };
                let count = texts.len() as u64;
                if other != shell || n != seq + count || event.position != first.position + count {
                    break;
                }
                texts.push(t);
                events = tail;
            }
            if texts.len() > 1 {
                pieces.push(Part::Run(json!({"position":first.position,"seq":seq,"texts":texts,
                    "left":shell.left.strip_prefix(prefix)?,"middle":shell.middle,"right":shell.right,"text_first":shell.text_first})));
                saved = true;
                continue;
            }
        }
        let mut literal = Box::new(first.clone());
        if !prefix.is_empty() {
            literal.frame = first.frame.strip_prefix(prefix)?.into();
        }
        pieces.push(Part::Literal(literal));
    }
    saved.then(|| Packet::Packed {
        first: page.first,
        last: page.last,
        pieces,
        worker: (!prefix.is_empty()).then(|| prefix.to_owned()),
    })
}

fn within_page_limit(bytes: usize) -> bool {
    bytes <= 1 << 27
}

#[test]
fn page_limit_matches_the_decoder() {
    assert!(within_page_limit(1 << 27));
    assert!(!within_page_limit((1 << 27) + 1));
}

pub(super) fn refused(status: StatusCode, reason: &str) -> Reply {
    (status, Json(json!({"reason":reason}))).into_response()
}
pub(super) fn person(identity: Option<Extension<Caller>>) -> bool {
    matches!(identity,Some(Extension(Caller::Person{subject})) if !subject.trim().is_empty() && subject.len()<=512)
}

impl Joined {
    pub(crate) fn changed(&self, session: &str) {
        self.notices.send(session.to_owned());
    }

    async fn transcript(
        self,
        identity: Option<Extension<Caller>>,
        slot: Option<Extension<Arc<tokio::sync::OwnedSemaphorePermit>>>,
        headers: axum::http::HeaderMap,
        body: Bytes,
    ) -> Reply {
        if !person(identity.clone()) {
            return refused(StatusCode::FORBIDDEN, "person required");
        }
        let Ok(q) = serde_json::from_slice::<TranscriptAsk>(&body) else {
            return refused(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid transcript request",
            );
        };
        if q.before.is_some() && q.after.is_some() {
            return refused(StatusCode::UNPROCESSABLE_ENTITY, "choose before or after");
        }
        let answers = self.offers.answer_history && crate::http::reads(&headers, "answers");
        let bounded = self.link_owner.is_some();
        let result = tasks::blocking(timings::carry_call(move || {
            let _slot = slot;
            self.check_read(identity.as_deref(), &q.session)?;
            let hint = headers.get("matrix-tail").and_then(|v| v.to_str().ok());
            let runs = crate::http::reads(&headers, "text_runs");
            let opening = crate::http::reads(&headers, "complete64").then(|| {
                if crate::http::reads(&headers, "screen160") {
                    160
                } else {
                    64
                }
            });
            self.read_open(&q.session, |tx| {
                tail_bytes(tx, &q, answers, hint, runs, opening)
            })
        }))
        .await;
        match result {
            Ok(Ok(bytes)) if !bounded || within_page_limit(bytes.len()) => (
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                bytes,
            )
                .into_response(),
            _ => refused(StatusCode::CONFLICT, "session transcript unavailable"),
        }
    }

    /// Whether this person may read the session. Every read asks, also each
    /// later part of a longer one.
    pub(super) fn check_read(&self, identity: Option<&Caller>, session: &str) -> Result<()> {
        if self.link_owner.is_none() {
            return Ok(());
        }
        let Some(Caller::Person { subject }) = identity else {
            anyhow::bail!("person required")
        };
        // A copy that this person may read still shows the beginning
        // of its deleted source. Without one nobody asks for it.
        let named = self.db.read_with(|tx| purge::shown_by(tx, session))?;
        ensure!(
            named.iter().any(|s| self.transfer(subject, s).is_ok()),
            "session unavailable"
        );
        Ok(())
    }

    /// A read of a session that is here and belongs to this service.
    pub(super) fn read_open<T>(
        &self,
        session: &str,
        read: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.db.read_with(|tx| {
            if let Some(reg) = Self::registration_in(tx, session)? {
                ensure!(
                    self.selected.is_none() || self.member(&reg).is_some(),
                    "wrong account"
                );
            } else {
                // What a copy still shows of its deleted source.
                purge::archive(tx, session)?.context("unknown session")?;
            }
            read(tx)
        })
    }

    fn watch(
        &self,
        identity: Option<Extension<Caller>>,
        stop: Option<Extension<watch::Receiver<bool>>>,
        headers: &axum::http::HeaderMap,
        body: Bytes,
    ) -> Reply {
        if !person(identity) {
            return refused(StatusCode::FORBIDDEN, "person required");
        }
        if !body.is_empty()
            && !matches!(serde_json::from_slice::<Value>(&body),Ok(Value::Object(o)) if o.is_empty())
        {
            return refused(
                StatusCode::UNPROCESSABLE_ENTITY,
                "expected empty watch request",
            );
        }
        let rx = self.notices.subscribe();
        let mut ticks = clock::interval(Duration::from_secs(10));
        ticks.set_missed_tick_behavior(clock::MissedTickBehavior::Skip);
        let beats = crate::http::reads(headers, "beat");
        let orders = crate::http::reads(headers, "order");
        let ages = crate::http::reads(headers, "age");
        // The first line then names the last notice that is not in this watch.
        // A list that was begun after that needs no second reading.
        let mut began = crate::http::reads(headers, "began").then(|| self.notices.told());
        let notices = self.notices.clone();
        let lines = stream::unfold((rx, ticks, false), move |(mut rx, mut ticks, mut old)| {
            let (began, notices) = (began.take(), notices.clone());
            async move {
                // A heartbeat never means "reload". End on lag so reconnect
                // forces a full list read instead of hiding missed updates.
                // A page that knows the word can tell it from a change of the list.
                let (session, order, beat) = tokio::select! {
                    biased;
                    _ = ticks.tick() => (None, began, beats.then_some(true)),
                    // Without a name something beside the sessions changed.
                    change = rx.recv() => {
                        let (session, order) = change.ok()?;
                        (Some(session).filter(|s| !s.is_empty()), Some(order), None)
                    }
                    () = notices.turned(old), if ages && beats => (None, None, Some(true)),
                };
                let age_ms = notices.age_ms().filter(|_| ages && beat.is_some());
                old = age_ms.map_or(old, |age| age > super::order::OLD_MS);
                let library = (session.as_deref() == Some("library")).then_some(true);
                let session = session.filter(|_| library.is_none());
                let line = serde_json::to_string(&Notice {
                    order: order.filter(|_| began.is_some() || (orders && session.is_some())),
                    session,
                    library,
                    age_ms,
                    beat,
                })
                .map(|s| s + "\n");
                Some((line, (rx, ticks, old)))
            }
        });
        (
            [
                (header::CONTENT_TYPE, "application/x-ndjson"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            Body::from_stream(lines.take_until(async move {
                if let Some(Extension(mut stop)) = stop {
                    let _ = stop.wait_for(|done| *done).await;
                } else {
                    std::future::pending::<()>().await;
                }
            })),
        )
            .into_response()
    }

    pub(crate) fn read_routes(self) -> Router {
        let s = self.clone();
        let (search, grow) = (self.clone(), self.clone());
        Router::new()
            .route(
                "/v1/transcript/search",
                post(move |headers, id, slot, body| search.search(headers, id, slot, body)),
            )
            .route(
                "/v1/transcript/follow",
                post(move |id, stop, headers, body| grow.grow(id, stop, headers, body)),
            )
            .route(
                "/v1/transcript",
                post(move |id, slot, headers, body| s.transcript(id, slot, headers, body)),
            )
            .route(
                "/v1/watch",
                post(
                    move |id, stop, headers: axum::http::HeaderMap, body| async move {
                        self.watch(id, stop, &headers, body)
                    },
                ),
            )
    }
}

// Follow can leave a batch early. A redundant wake costs only a read.
pub(super) struct Changed<'a>(pub &'a Joined, pub &'a str);
impl Drop for Changed<'_> {
    fn drop(&mut self) {
        self.0.changed(self.1);
    }
}
