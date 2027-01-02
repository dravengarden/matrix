//! Reply text stays in the transcript. The native index holds only positions.
use super::*;

/// Characters of one page, also for a reader that asks for more.
pub(super) const PAGE: u64 = 8192;

/// One message, of which only the asked page is kept.
#[derive(Default)]
struct Message {
    length: u64,
    text: String,
    id: Option<Value>,
    /// Holds more than whitespace.
    said: bool,
    over: bool,
}

impl Message {
    fn takes(&self, id: Option<&Value>) -> bool {
        // Text without an ID goes on with a message that has one.
        !self.over && (id.is_none() || self.id.as_ref() == id)
    }

    fn push(&mut self, text: &str, page: &std::ops::Range<u64>) {
        self.said |= !text.trim().is_empty();
        for c in text.chars() {
            if page.contains(&self.length) {
                self.text.push(c);
            }
            self.length += 1;
        }
    }
}

/// The last message that says something. One of only whitespace after it
/// takes nothing away, and stands for nothing if more follows.
struct Last {
    page: std::ops::Range<u64>,
    answer: Message,
    next: Option<Message>,
    earlier: u64,
}

/// A page of the answer. `earlier` counts the messages before it that said
/// something, because they are not part of it.
pub(super) struct Answer {
    pub text: String,
    pub next: u64,
    pub earlier: u64,
    pub total: u64,
}

impl Last {
    fn new(offset: u64, limit: u64) -> Self {
        Self {
            page: offset..offset + limit,
            answer: Message::default(),
            next: None,
            earlier: 0,
        }
    }

    fn push(&mut self, said: body::Said) {
        let (text, id) = match said {
            body::Said::Text(text, _) if text.is_empty() => return,
            body::Said::Text(text, id) => (text, id),
            // Reports after the last word do not take the answer away.
            body::Said::Work => {
                self.answer.over = true;
                self.next = None;
                return;
            }
            body::Said::Aside => return,
        };
        let same = self.answer.takes(id.as_ref());
        if same && (self.next.is_none() || id.is_some()) {
            self.next = None;
            return self.answer.push(&text, &self.page);
        }
        let mut next = match self.next.take() {
            Some(next) if next.takes(id.as_ref()) => next,
            _ => Message {
                id,
                ..Message::default()
            },
        };
        next.push(&text, &self.page);
        if next.said {
            self.earlier += u64::from(self.answer.said);
            self.answer = next;
        } else {
            self.next = Some(next);
        }
    }

    fn finish(self) -> Option<Answer> {
        let more = self.answer.length > self.page.end;
        self.answer.said.then_some(Answer {
            text: self.answer.text,
            next: if more { self.page.end } else { 0 },
            earlier: self.earlier,
            total: self.answer.length,
        })
    }
}

impl Joined {
    /// The worker's word for the end of a turn. An exit has none.
    pub(super) fn stop_reason(&self, session: &str, id: &str) -> Result<Option<String>> {
        use rusqlite::OptionalExtension;
        // One indexed row, and only for a turn that has ended.
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT json_extract(t.frame,'$.frame.event.stop_reason')
                FROM service_end e JOIN transcript_events t
                ON t.session=e.session AND t.epoch=e.worker AND t.seq=e.position
                WHERE e.session=? AND e.attempt=?",
                    (session, id),
                    |r| r.get(0),
                )
                .optional()?
                .flatten())
        })
    }

    /// The reply as a history shows it: half an answer says that it is one.
    pub(super) fn shown_answer(&self, session: &str, id: &str) -> Result<Option<ReplyPage>> {
        let Some(mut reply) = self.answer(session, id, 0)? else {
            return Ok(None);
        };
        let mark = match self.stop_reason(session, id)?.as_deref() {
            Some("MaxTokens" | "max_tokens") => {
                "\n\n[The answer was cut off at the model's length limit.]"
            }
            Some(r) if events::Ending::of(r) == events::Ending::Failed => {
                "\n\n[This turn ended with an error. The answer can be incomplete.]"
            }
            _ => return Ok(Some(reply)),
        };
        // A history cuts a reply at PAGE, and the mark must not be what goes.
        // The whole text stays behind the reference.
        let room = PAGE as usize - mark.chars().count();
        if let Some((end, _)) = reply.text.char_indices().nth(room) {
            reply.text.truncate(end);
        }
        reply.text += mark;
        Ok(Some(reply))
    }

    /// What the agent said last in this turn, without its progress notes.
    pub(super) fn final_answer(
        &self,
        session: &str,
        id: &str,
        offset: u64,
        chars: u64,
    ) -> Result<Option<Answer>> {
        self.part_of_answer(session, id, offset, chars.clamp(1, PAGE))
    }
    /// All of it, or a `next` other than 0 when it is longer than `chars`.
    pub(super) fn whole_answer(
        &self,
        session: &str,
        id: &str,
        chars: u64,
    ) -> Result<Option<Answer>> {
        self.part_of_answer(session, id, 0, chars)
    }
    fn part_of_answer(
        &self,
        session: &str,
        id: &str,
        offset: u64,
        chars: u64,
    ) -> Result<Option<Answer>> {
        ensure!(offset <= 9_007_199_254_740_991 - chars, "invalid offset");
        self.db.read_with(|tx| {
            use rusqlite::OptionalExtension;
            let range: Option<(String, u64, u64)> = tx
                .query_row(
                    "SELECT b.worker,b.position,e.position FROM service_begin b
                JOIN service_end e USING(session,attempt,worker)
                WHERE b.session=? AND b.attempt=?",
                    (session, id),
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((worker, mut after, end)) = range else {
                return Ok(None);
            };
            let stream = transcript::Stream::new(session, &worker)?;
            let mut last = Last::new(offset, chars);
            while after + 1 < end {
                let page = stream.page(tx, after, 128)?;
                ensure!(!page.events.is_empty(), "missing transcript");
                for event in page.events {
                    after = event.sequence();
                    if after >= end {
                        break;
                    }
                    if !event.is_opaque() {
                        last.push(body::Body::said(event.raw())?);
                    }
                }
            }
            Ok(last.finish())
        })
    }
    pub(super) fn answer(&self, session: &str, id: &str, offset: u64) -> Result<Option<ReplyPage>> {
        self.db.read_with(|tx| {
            use rusqlite::OptionalExtension;
            let range = tx
                .query_row(
                    "SELECT b.worker,b.position,e.position FROM service_begin b
                JOIN service_end e USING(session,attempt,worker)
                WHERE b.session=? AND b.attempt=?",
                    (session, id),
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, u64>(1)?,
                            r.get::<_, u64>(2)?,
                        ))
                    },
                )
                .optional()?;
            let Some((worker, begin, end)) = range else {
                return Ok(None);
            };
            let stream = transcript::Stream::new(session, &worker)?;
            let mut after = begin;
            let mut last = None;
            let mut reply = String::new();
            let mut skip = offset;
            let mut left = 8193;
            while after + 1 < end && left > 0 {
                let page = stream.page(tx, after, 8)?;
                ensure!(!page.events.is_empty(), "missing transcript");
                for event in page.events {
                    after = event.sequence();
                    if after >= end || left == 0 {
                        break;
                    }
                    if event.is_opaque() {
                        continue;
                    }
                    if let body::Body::Text(text, message) = body::Body::decode(event.raw())? {
                        let separator = if last.is_some() && message.is_some() && last != message {
                            "\n\n"
                        } else {
                            ""
                        };
                        if message.is_some() {
                            last = message;
                        }
                        for c in separator.chars().chain(text.chars()) {
                            if skip > 0 {
                                skip -= 1;
                                continue;
                            }
                            if left == 0 {
                                break;
                            }
                            reply.push(c);
                            left -= 1;
                        }
                    }
                }
            }
            let next = if left == 0 {
                reply.pop();
                offset + 8192
            } else {
                0
            };
            Ok((!reply.is_empty()).then(|| ReplyPage {
                tag: ReplyTag::Reply,
                session: session.into(),
                reference: format!("/sessions/{session}/transcript/{id}"),
                offset,
                text: reply,
                next,
            }))
        })
    }
}

impl Joined {
    // Resolve only committed questions from the worker bound to this attempt.
    // The dense session number is independent of the worker's raw position.
    pub(super) fn question_page(
        &self,
        session: &str,
        attempt: &str,
        sequence: u64,
        offset: u64,
    ) -> Result<(String, ReplyPage)> {
        let q = self.recorded_question(session, attempt, sequence)?;
        let request = q.request_id;
        let title = q.title;
        let mut chars = title.chars().skip(usize::try_from(offset)?);
        let text: String = chars.by_ref().take(8192).collect();
        ensure!(!text.is_empty(), "invalid offset");
        Ok((
            request,
            ReplyPage {
                tag: ReplyTag::Reply,
                session: session.into(),
                reference: format!("/sessions/{session}/question/{sequence}/{attempt}"),
                text,
                offset,
                next: if chars.next().is_some() {
                    offset + 8192
                } else {
                    0
                },
            },
        ))
    }

    pub(super) fn recorded_question(
        &self,
        session: &str,
        attempt: &str,
        sequence: u64,
    ) -> Result<body::Question> {
        self.db.read_with(|tx| {
            let (epoch, mut after): (String, u64) = tx.query_row(
                "SELECT worker,position FROM service_begin WHERE session=? AND attempt=?",
                (session, attempt),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let stream = transcript::Stream::new(session, &epoch)?;
            loop {
                let page = stream.page(tx, after, 8)?;
                ensure!(!page.events.is_empty(), "missing question");
                for e in page.events {
                    after = e.sequence();
                    let Some(n) = e.session_sequence() else {
                        continue;
                    };
                    ensure!(n <= sequence, "wrong question");
                    if n != sequence {
                        continue;
                    }
                    ensure!(!e.is_opaque(), "opaque event");
                    let body::Body::Ask(question) = body::Body::decode(e.raw())? else {
                        anyhow::bail!("wrong event")
                    };
                    return Ok(question);
                }
            }
        })
    }

    pub(super) fn approval(
        &self,
        session: &str,
        attempt: &str,
        q: &Value,
        reasked: bool,
    ) -> Result<Approval> {
        let seq = q["source"]["sequence"]
            .as_u64()
            .context("missing sequence")?;
        let (request, page) = self.question_page(session, attempt, seq, 0)?;
        ensure!(
            q["request"] == request && q["source"]["session"] == session,
            "wrong question"
        );
        let note = if reasked {
            "The earlier answer may not have arrived. Choose again. "
        } else {
            ""
        };
        let question = format!("{note}{}", page.text);
        let truncated = question.chars().count() > 8192;
        Ok(Approval {
            tag: ApprovalTag::Approval,
            epoch: q["source"]["epoch"].as_u64().context("missing epoch")?,
            sequence: seq,
            request,
            question: question.chars().take(8192).collect(),
            reference: (truncated || page.next != 0).then_some(page.reference),
            options: serde_json::from_value(q["options"].clone())?,
        })
    }
}

/// One follower can hold at most one history page of completed replies.
#[derive(Default)]
pub(super) struct Replies(std::collections::BTreeMap<String, Option<ReplyPage>>);

impl Replies {
    pub(super) fn get(
        &mut self,
        id: &str,
        read: impl FnOnce() -> Result<Option<ReplyPage>>,
    ) -> Result<Option<ReplyPage>> {
        // The caller has just verified the written attempt and service_end.
        // Its transcript range is immutable. Never remember a failed read.
        if let Some(reply) = self.0.get(id) {
            return Ok(reply.clone());
        }
        let reply = read()?;
        if self.0.len() == 32 {
            self.0.clear();
        }
        self.0.insert(id.to_owned(), reply.clone());
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use body::Said;

    fn said(parts: Vec<Said>, offset: u64, limit: u64) -> Option<(String, u64, u64)> {
        let mut last = Last::new(offset, limit);
        for part in parts {
            last.push(part);
        }
        last.finish().map(|a| (a.text, a.next, a.earlier))
    }
    fn text(id: &str, text: &str) -> Said {
        Said::Text(text.into(), (!id.is_empty()).then(|| json!(id)))
    }
    fn whole(parts: Vec<Said>) -> (String, u64) {
        let (text, next, earlier) = said(parts, 0, PAGE).unwrap();
        assert_eq!(next, 0);
        (text, earlier)
    }

    #[test]
    fn only_the_last_message_is_the_answer() {
        let split = vec![text("a", "I'll look."), text("b", "{"), text("b", "}")];
        assert_eq!(whole(split), ("{}".into(), 1));
        let tool = vec![text("", "Look"), Said::Work, text("", "{}")];
        assert_eq!(whole(tool), ("{}".into(), 1));
        // Notes and text without an ID stay in the message.
        let notes = vec![text("a", "{"), Said::Aside, text("", "}")];
        assert_eq!(whole(notes), ("{}".into(), 0));
        let named = vec![text("", "Earlier"), text("a", "{}")];
        assert_eq!(whole(named), ("{}".into(), 1));
        // An answer in several messages: the others are counted.
        let parts = vec![text("a", "One"), text("b", "Two"), text("c", "Three")];
        assert_eq!(whole(parts), ("Three".into(), 2));
    }

    #[test]
    fn a_message_without_content_takes_no_answer_away() {
        let kept = ("{}".to_owned(), 0);
        for blank in ["", "\n", " \t\r\n"] {
            assert_eq!(whole(vec![text("a", "{}"), text("b", blank)]), kept);
            let (a, b, c) = (text("a", "{}"), text("b", blank), text("c", blank));
            assert_eq!(whole(vec![a, b, c]), kept);
            let tool = vec![text("a", "{}"), Said::Work, text("b", blank), Said::Work];
            assert_eq!(whole(tool), kept);
            let unnamed = vec![text("", "{}"), Said::Work, text("", blank)];
            assert_eq!(whole(unnamed), kept);
            // The answer goes on after it.
            let halves = vec![text("a", "{"), text("b", blank), text("a", "}")];
            assert_eq!(whole(halves), kept);
            assert!(said(vec![text("a", blank), text("b", blank)], 0, PAGE).is_none());
        }
        // The space before a new answer belongs to it, also for its pages.
        let parts = || vec![text("a", "old"), text("b", "\n "), text("b", "new")];
        assert_eq!(whole(parts()), ("\n new".into(), 1));
        assert_eq!(said(parts(), 1, 2), Some((" n".into(), 3, 1)));
        assert_eq!(said(parts(), 3, 2), Some(("ew".into(), 0, 1)));
    }

    #[test]
    fn pages_of_the_answer_do_not_overlap() {
        let parts = || vec![text("a", "progress"), text("b", "héllo"), text("b", "!")];
        assert_eq!(said(parts(), 0, 4), Some(("héll".into(), 4, 1)));
        assert_eq!(said(parts(), 4, 4), Some(("o!".into(), 0, 1)));
        assert_eq!(said(parts(), 0, 6), Some(("héllo!".into(), 0, 1)));
        assert_eq!(said(parts(), 6, 4), Some((String::new(), 0, 1)));
    }
}

#[test]
fn follow_work_reads_each_completed_reply_once() -> Result<()> {
    let mut replies = Replies::default();
    assert!(
        replies
            .get("text", || anyhow::bail!("read failed"))
            .is_err()
    );
    let mut reads = 0;
    for _ in 0..10 {
        for id in ["text", "empty"] {
            let reply = replies.get(id, || {
                reads += 1;
                Ok((id == "text").then(|| ReplyPage {
                    tag: ReplyTag::Reply,
                    session: "n-a".into(),
                    reference: "first".into(),
                    offset: 0,
                    text: "unchanged".into(),
                    next: 0,
                }))
            })?;
            assert_eq!(
                reply.map(|r| r.text),
                (id == "text").then(|| "unchanged".to_string())
            );
        }
    }
    assert_eq!(reads, 2);
    Ok(())
}
