//! The two sessionDraftTrash requests. A library copy and its source change
//! in the same transaction. No second delete, even after a lost reply.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Change {
    Trash {
        session: String,
        id: String,
        operation_id: String,
        expected_text: String,
        expected_content: Vec<Value>,
        expected_schedule: Option<Value>,
        title: String,
        attachments: Vec<Value>,
    },
    Restore {
        session_id: String,
        id: String,
        operation_id: String,
        expected_revision: i64,
        expected_trashed_at_ms: i64,
    },
}

fn conflict(reason: &str) -> (Code, Value) {
    (Code::CONFLICT, json!({"error":reason}))
}
/// The page saves a send without a confirmed answer under this prefix.
pub(in crate::join) const RECOVERY: &str = "recovery-";
const CHANGED: &str =
    "This draft was edited, attached, or rescheduled elsewhere; refresh and try again";
const STALE: &str = "Draft changed or was already restored elsewhere; refresh and try again";

// Same deterministic tier-M identifier as the original archive.
fn archive_id(owner: &str, s: &str, row: &str, op: &str) -> String {
    let digest = Sha256::digest(format!("{owner}:{s}:{row}:{op}"));
    let mut result = String::from("sd-");
    let mut bits = 0_u64;
    for b in &digest[..5] {
        bits = (bits << 8) | u64::from(*b);
    }
    for i in (0..8).rev() {
        result.push(char::from(
            b"0123456789abcdefghjkmnpqrstvwxyz"[((bits >> (5 * i)) & 31) as usize],
        ));
    }
    result
}

fn receipt(tx: &Transaction<'_>, owner: &str, key: &str) -> Result<Option<Vec<u8>>> {
    Ok(tx
        .query_row(
            "SELECT digest FROM library_operations WHERE owner=? AND operation=?",
            (owner, key),
            |r| r.get(0),
        )
        .optional()?)
}

fn remember(tx: &Transaction<'_>, owner: &str, key: &str, digest: &[u8]) -> Result<()> {
    tx.execute(
        "INSERT INTO library_operations VALUES(?,?,?)",
        (owner, key, digest),
    )?;
    Ok(())
}

fn archived(doc: &Value) -> (Code, Value) {
    (
        Code::OK,
        json!({"archived":true,"removed":true,"draft":{"id":doc["id"],"title":doc["title"],"revision":doc["revision"],"trashed_at_ms":doc["trashed_at_ms"]}}),
    )
}

impl Change {
    pub(super) fn session(&self) -> &str {
        match self {
            Self::Trash { session, .. } => session,
            Self::Restore { session_id, .. } => session_id,
        }
    }
    fn operation(&self) -> &str {
        match self {
            Self::Trash { operation_id, .. } | Self::Restore { operation_id, .. } => operation_id,
        }
    }

    fn fingerprint(&self) -> Result<sha2::digest::Output<Sha256>> {
        // Attachment display IDs can differ on reload. expected_content pins every byte.
        let mut request = json!(self);
        if let Some(fields) = request.as_object_mut() {
            fields.remove("attachments");
        }
        Ok(Sha256::digest(serde_json::to_vec(&request)?))
    }

    pub(super) fn apply(
        self,
        service: &Joined,
        tx: &Transaction<'_>,
        owner: &str,
        now: i64,
        full: bool,
    ) -> Result<(Code, Value)> {
        let s = self.session().to_owned();
        let Some(reg) = Joined::registration_in(tx, &s)? else {
            return Ok(conflict("unknown session"));
        };
        if !service.offers.drafts
            || !Joined::person_matches(&Principal::Person(owner.to_owned()), &reg)
            || (service.selected.is_some() && service.member(&reg).is_none())
        {
            return Ok((Code::FORBIDDEN, json!({"error":"person required"})));
        }
        let op = self.operation();
        if !valid_id(op) {
            return Ok(invalid("Invalid document operation"));
        }
        let key = format!("session/{op}");
        let digest = self.fingerprint()?;
        let op = op.to_owned();
        let prior = receipt(tx, owner, &key)?;
        if prior.as_deref().is_some_and(|d| d != &digest[..]) {
            return Ok(invalid("Operation already used"));
        }
        if prior.is_none() && shelved::open(tx, &s).is_err() {
            return Ok(conflict(shelved::RESTORE));
        }
        let reply = match self {
            Self::Trash {
                id,
                expected_text,
                expected_content,
                expected_schedule,
                title,
                mut attachments,
                ..
            } => {
                let doc_id = archive_id(owner, &s, &id, &op);
                if prior.is_some() {
                    return previous_archive(tx, owner, &doc_id);
                }
                let Some((mark, more)) = shown(
                    tx,
                    &s,
                    &id,
                    &expected_text,
                    &expected_content,
                    expected_schedule.as_ref(),
                )?
                else {
                    if expected_schedule.is_some() && timers::accepted(tx, &s, &id)? {
                        return Ok((Code::GONE, json!({"error":timers::ACCEPTED})));
                    }
                    return Ok(conflict(CHANGED));
                };
                if attachments.len() != expected_content.len() {
                    return Ok(conflict(CHANGED));
                }
                for ((a, block), part) in attachments
                    .iter_mut()
                    .zip(expected_content)
                    .zip(more.content.iter().flatten())
                {
                    if a.get("block") != Some(&block) {
                        return Ok(conflict(CHANGED));
                    }
                    a["session_part"] = json!(part);
                }
                if document(tx, owner, &doc_id)?.is_some() {
                    return Ok(conflict(STALE));
                }
                let mutation = DraftMutation {
                    operation_id: format!("a-{digest:x}"),
                    document_id: doc_id.clone(),
                    expected_revision: 0,
                    change: DraftChange::Create {
                        kind: DraftKind::Document,
                        title,
                        parent_id: None,
                        body: more.text,
                        attachments,
                        trashed: true,
                        source_session_id: Some(s.clone()),
                    },
                };
                let (code, doc) = mutate(tx, owner, mutation, now, full)?;
                if !code.is_success() {
                    return Ok((code, doc));
                }
                drafts::take(tx, &s, &mark)?;
                if mark.id.starts_with(RECOVERY) {
                    remember(tx, owner, &format!("{RECOVERY}{doc_id}"), &digest)?;
                }
                remember(
                    tx,
                    owner,
                    &format!("source/{doc_id}"),
                    &Sha256::digest(serde_json::to_vec(&doc)?),
                )?;
                archived(&doc)
            }
            Self::Restore {
                id,
                expected_revision,
                expected_trashed_at_ms,
                ..
            } => {
                // The warning and the skip in "send all" follow this prefix.
                let recovery =
                    receipt(tx, owner, &format!("{RECOVERY}{id}"))?.map_or("", |_| RECOVERY);
                let cmid = format!(
                    "{recovery}restore-{}",
                    &format!("{:x}", Sha256::digest(format!("{owner}:{id}:{op}")))[..32]
                );
                let answer = (
                    Code::OK,
                    json!({"session_id":s,"restored_draft_id":cmid,"restored_cmid":cmid,"purged_draft_id":id}),
                );
                if prior.is_some() {
                    return Ok(answer);
                }
                let Some(doc) = document(tx, owner, &id)? else {
                    return Ok((
                        Code::GONE,
                        json!({"error":"This draft was permanently deleted"}),
                    ));
                };
                if !doc.deleted
                    || doc.source_session_id.as_deref() != Some(&s)
                    || doc.revision != expected_revision
                    || doc.trashed_at_ms != Some(expected_trashed_at_ms)
                    || receipt(tx, owner, &format!("source/{id}"))?.as_deref()
                        != Some(&Sha256::digest(serde_json::to_vec(&json!(doc))?)[..])
                {
                    return Ok(conflict(STALE));
                }
                if full {
                    return Ok(conflict(shelved::FULL));
                }
                put_back(tx, owner, &s, &cmid, doc)?;
                answer
            }
        };
        remember(tx, owner, &key, &digest)?;
        Ok(reply)
    }
}

// These bytes were copied out of this session and the document digest
// was checked above. No other library document can supply upload references.
fn put_back(
    tx: &Transaction<'_>,
    owner: &str,
    s: &str,
    cmid: &str,
    doc: DraftDocument,
) -> Result<()> {
    let mut parts = Vec::new();
    for a in doc.attachments {
        let part: UploadPart = serde_json::from_value(a["session_part"].clone())?;
        let block = &a["block"];
        let (media, blob) = match part.r#type {
            UploadKind::Image => (&block["mimeType"], &block["data"]),
            UploadKind::File => (&block["resource"]["mimeType"], &block["resource"]["blob"]),
        };
        let data = STANDARD.decode(blob.as_str().context("missing attachment")?)?;
        ensure!(
            format!("{:x}", Sha256::digest(&data)) == part.digest,
            "attachment changed"
        );
        let mime = media.as_str().context("missing media")?;
        tx.execute(
            "INSERT OR IGNORE INTO service_uploads(digest,media,data) VALUES(?,?,?)",
            (&part.digest, mime, &data),
        )?;
        ensure!(
            uploads::read(tx, &part.digest)? == (mime.to_owned(), data),
            "attachment conflict"
        );
        parts.push(part);
    }
    drafts::keep(
        tx,
        s,
        cmid,
        &uploads::More {
            text: doc.body,
            content: (!parts.is_empty()).then_some(parts),
        },
    )?;
    tx.execute(
        "DELETE FROM library_documents WHERE owner=? AND id=?",
        (owner, &doc.id),
    )?;
    tx.execute(
        "INSERT INTO library_purged VALUES(?,?,?)",
        (owner, &doc.id, doc.revision + 1),
    )?;
    Ok(())
}

fn shown(
    tx: &Transaction<'_>,
    s: &str,
    id: &str,
    expected_text: &str,
    expected_content: &[Value],
    expected_schedule: Option<&Value>,
) -> Result<Option<(DraftMark, uploads::More)>> {
    let row = tx
        .query_row(
            "SELECT d.revision,d.body,t.schedule FROM service_drafts d
         LEFT JOIN draft_timers t USING(session,id,revision)
         WHERE d.session=? AND d.id=? AND d.body IS NOT NULL",
            (s, id),
            |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Option<Vec<u8>>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((revision, bytes, timer)) = row else {
        return Ok(None);
    };
    let schedule = timer
        .as_deref()
        .map(serde_json::from_slice::<Value>)
        .transpose()?;
    let mark = DraftMark {
        id: id.to_owned(),
        revision,
    };
    let more: uploads::More = serde_json::from_slice(&bytes)?;
    if more.text != expected_text
        || schedule.as_ref() != expected_schedule
        || more.preview_blocks(tx)? != expected_content
    {
        return Ok(None);
    }
    Ok(Some((mark, more)))
}

fn previous_archive(tx: &Transaction<'_>, owner: &str, id: &str) -> Result<(Code, Value)> {
    let Some(doc) = document(tx, owner, id)? else {
        return Ok((
            Code::GONE,
            json!({"error":"This draft was permanently deleted"}),
        ));
    };
    if !doc.deleted || doc.revision != 1 {
        return Ok(conflict(STALE));
    }
    Ok(archived(&json!(doc)))
}
