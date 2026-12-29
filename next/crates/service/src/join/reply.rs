//! Reply text stays in the transcript. The native index holds only positions.
use super::*;

/// Characters of one page, also for a reader that asks for more.
pub(super) const PAGE: u64 = 8192;

/// The last message so far, of which only the asked page is kept.
struct Last {
    offset: u64,
    limit: u64,
    length: u64,
    text: String,
    id: Option<Value>,
    over: bool,
}

impl Last {
    fn new(offset: u64, limit: u64) -> Self {
        Self {
            offset,
            limit,
            length: 0,
            text: String::new(),
            id: None,
            over: false,
        }
    }

    fn push(&mut self, said: body::Said) {
        let (text, id) = match said {
            body::Said::Text(text, _) if text.is_empty() => return,
            body::Said::Text(text, id) => (text, id),
            // Reports after the last word do not take the answer away.
            body::Said::Work => {
                self.over = true;
                return;
            }
            body::Said::Aside => return,
        };
        // Text without an ID goes on with a message that has one. A first ID
        // or another one starts a message, also after text without any.
        if self.over || (id.is_some() && self.id != id) {
            *self = Self::new(self.offset, self.limit);
        }
        if id.is_some() {
            self.id = id;
        }
        for c in text.chars() {
            if (self.offset..self.offset + self.limit).contains(&self.length) {
                self.text.push(c);
            }
            self.length += 1;
        }
    }

    fn page(self) -> (String, u64) {
        let end = self.offset + self.limit;
        (self.text, if self.length > end { end } else { 0 })
    }
}

impl Joined {
    /// What the agent said last in this turn, without its progress notes.
    pub(super) fn final_answer(
        &self,
        session: &str,
        id: &str,
        offset: u64,
        chars: u64,
    ) -> Result<Option<(String, u64)>> {
        ensure!(offset <= 9_007_199_254_740_991 - PAGE, "invalid offset");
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
            let mut last = Last::new(offset, chars.clamp(1, PAGE));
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
            let (text, next) = last.page();
            Ok((!text.is_empty()).then_some((text, next)))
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

#[cfg(test)]
mod tests {
    use super::*;
    use body::Said;

    fn said(parts: Vec<Said>, offset: u64, limit: u64) -> (String, u64) {
        let mut last = Last::new(offset, limit);
        for part in parts {
            last.push(part);
        }
        last.page()
    }
    fn text(id: &str, text: &str) -> Said {
        Said::Text(text.into(), (!id.is_empty()).then(|| json!(id)))
    }

    #[test]
    fn only_the_last_message_is_the_answer() {
        let whole = |parts| said(parts, 0, PAGE).0;
        assert_eq!(
            whole(vec![
                text("a", "I'll look."),
                text("b", "{"),
                text("b", "}")
            ]),
            "{}"
        );
        assert_eq!(
            whole(vec![text("", "Look"), Said::Work, text("", "{}")]),
            "{}"
        );
        // Notes and text without an ID stay in the message.
        assert_eq!(
            whole(vec![text("a", "{"), Said::Aside, text("", "}")]),
            "{}"
        );
        assert_eq!(whole(vec![text("", "Earlier"), text("a", "{}")]), "{}");
        assert_eq!(
            whole(vec![text("a", "{}"), Said::Work, text("b", "")]),
            "{}"
        );
    }

    #[test]
    fn pages_of_the_answer_do_not_overlap() {
        let parts = || vec![text("a", "progress"), text("b", "héllo"), text("b", "!")];
        assert_eq!(said(parts(), 0, 4), ("héll".into(), 4));
        assert_eq!(said(parts(), 4, 4), ("o!".into(), 0));
        assert_eq!(said(parts(), 0, 6), ("héllo!".into(), 0));
        assert_eq!(said(parts(), 6, 4), (String::new(), 0));
    }
}
