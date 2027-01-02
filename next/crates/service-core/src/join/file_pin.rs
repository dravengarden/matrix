//! A person pins a file of the session's checkout. The snapshot is kept like
//! the one an agent presents, but the conversation gets no card for it.
use super::*;
use sha2::{Digest, Sha256};

/// Its place in the conversation is none. Earlier services know a snapshot
/// only by a position, so it has one that no conversation reaches.
const APART: u64 = 1 << 52;

impl Joined {
    /// The text comes from the Machine. One transaction of at most 128 pins.
    pub(crate) fn pin_file(&self, who: Caller, q: PinFile, text: &str) -> Result<PinDetail> {
        let s = &q.session;
        ensure!(
            self.owns_session(who, s) && !self.db.needs_review(),
            "not available"
        );
        ensure!(
            !text.trim().is_empty() && text.chars().count() <= 262144,
            "invalid document"
        );
        let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
        self.db.write_with(|tx| {
            shelved::open(tx, s)?;
            ensure!(!manage::resting(tx, s)?, "session unavailable");
            let pins = tx
                .prepare(
                    "SELECT metadata FROM message_pins WHERE session=?
                     AND json_extract(metadata,'$.unpinned') IS NOT TRUE LIMIT 128",
                )?
                .query_map([s], |r| r.get::<_, String>(0))?
                .map(|raw| Ok(serde_json::from_str(&raw?)?))
                .collect::<Result<Vec<PinMeta>>>()?;
            // The same file again, also after a lost answer.
            let same = |doc: &&PinMeta| {
                doc.first >= APART
                    && doc.digest == digest
                    && (doc.presentation.as_ref()).is_some_and(|p| p.path == q.path)
            };
            if let Some(doc) = pins.iter().find(same) {
                return Ok(PinDetail {
                    doc: doc.clone(),
                    text: text.into(),
                });
            }
            ensure!(pins.len() < 128, "pin limit reached");
            let position: u64 = tx.query_row(
                "SELECT max(coalesce(max(position),0)+1,?2) FROM presented_files WHERE session=?1",
                (s, APART),
                |r| r.get(0),
            )?;
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("pin unavailable"))?;
            let id = format!("n-pin-{:032x}", u128::from_le_bytes(bytes));
            let revision =
                (q.revision.clone()).unwrap_or_else(|| format!("Snapshot {}", &digest[..12]));
            let doc = PinMeta {
                session: s.clone(),
                first: position,
                last: position,
                created: (self.now)(),
                id: id.clone(),
                title: (q.title.clone()).unwrap_or_else(|| q.path.chars().take(256).collect()),
                unpinned: None,
                presentation: Some(Presentation {
                    path: q.path.clone(),
                    feedback: false,
                    agent_title: false,
                    summary: None,
                    revision,
                }),
                digest: digest.clone(),
            };
            tx.execute(
                "INSERT INTO message_pins VALUES(?,?,NULL,NULL,?)",
                (&id, s, serde_json::to_string(&doc)?),
            )?;
            tx.execute(
                "INSERT INTO presented_files VALUES(?,?,?,?,?,?)",
                (s, format!("person/{id}"), &digest, &id, position, text),
            )?;
            Ok(PinDetail {
                doc,
                text: text.into(),
            })
        })
    }
}
