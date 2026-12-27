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
                    let raw: Value = serde_json::from_str(event.raw())?;
                    if raw["frame"]["event"]["event"] != "update" {
                        continue;
                    }
                    let u = &raw["frame"]["event"]["update"];
                    if u["sessionUpdate"] == "agent_message_chunk"
                        && u["content"]["type"] == "text"
                        && let Some(text) = u["content"]["text"].as_str()
                    {
                        for c in text.chars() {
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
