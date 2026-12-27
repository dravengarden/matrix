//! Reply text stays in the transcript. The native index holds only positions.
use super::*;

impl Joined {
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
