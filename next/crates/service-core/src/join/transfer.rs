//! Attachment access under the scoped transport offer. A content hash is
//! evidence of integrity only. It is never a capability.
use super::*;
use axum::http::{HeaderMap, StatusCode, header};
use rusqlite::Transaction;

pub(super) struct Scope {
    person: String,
    session: String,
    legacy: bool,
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_link_uploads(
      person TEXT, session TEXT, digest TEXT, bytes INTEGER NOT NULL,
      PRIMARY KEY(person,session,digest)) STRICT, WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS link_uploads_digest ON service_link_uploads(digest);
         CREATE INDEX IF NOT EXISTS link_uploads_session ON service_link_uploads(session);",
    )?;
    Ok(())
}

impl Joined {
    pub(super) fn transfer(&self, subject: &str, session: &str) -> Result<Scope> {
        ensure!(
            self.link_owner.as_deref() == Some(subject)
                && !subject.trim().is_empty()
                && subject.len() <= 512,
            "person required"
        );
        ensure!(crate::id("session", session).is_ok(), "invalid session");
        let reg = self.registration(session)?;
        ensure!(
            self.selected.is_none() || self.member(&reg).is_some(),
            "wrong account"
        );
        let legacy = matches!(reg.owner, Principal::Person(_));
        ensure!(
            reg.owner.managed_by(&Principal::Person(subject.to_owned())),
            "wrong person"
        );
        Ok(Scope {
            person: subject.to_owned(),
            session: session.to_owned(),
            legacy,
        })
    }

    pub(super) fn transfer_header(
        &self,
        caller: Option<&Caller>,
        headers: &HeaderMap,
    ) -> Result<Option<Scope>, StatusCode> {
        let Some(Caller::Person { subject }) =
            caller.filter(|c| matches!(c,Caller::Person{subject} if !subject.trim().is_empty()))
        else {
            return Err(StatusCode::FORBIDDEN);
        };
        if self.link_owner.is_none() {
            return Ok(None);
        }
        if headers.contains_key(header::RANGE) || headers.contains_key(header::CONTENT_RANGE) {
            return Err(StatusCode::RANGE_NOT_SATISFIABLE);
        }
        let mut values = headers.get_all("matrix-session").iter();
        let session = values
            .next()
            .filter(|_| values.next().is_none())
            .and_then(|v| v.to_str().ok())
            .ok_or(StatusCode::FORBIDDEN)?;
        self.transfer(subject, session)
            .map(Some)
            .map_err(|_| StatusCode::FORBIDDEN)
    }
}

impl Scope {
    /// Nothing is added to a session in the Trash.
    pub(super) fn open(&self, tx: &Transaction<'_>) -> Result<()> {
        shelved::open(tx, &self.session)
    }
    pub(super) fn bind(&self, tx: &Transaction<'_>, digest: &str, bytes: u64) -> Result<()> {
        tx.execute(
            "INSERT OR IGNORE INTO service_link_uploads VALUES(?,?,?,?)",
            (&self.person, &self.session, digest, bytes),
        )?;
        let within: bool = tx.query_row(
            "SELECT count(*)<=1024 AND sum(bytes)<=1073741824
             FROM service_link_uploads WHERE person=? AND session=?",
            (&self.person, &self.session),
            |r| r.get(0),
        )?;
        ensure!(within, "attachment limit");
        Ok(())
    }

    pub(super) fn bound(&self, tx: &Transaction<'_>, digest: &str) -> Result<bool> {
        Ok(tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM service_link_uploads
             WHERE person=? AND session=? AND digest=?)",
            (&self.person, &self.session, digest),
            |r| r.get(0),
        )?)
    }
    pub(super) fn require(&self, tx: &Transaction<'_>, digest: &str) -> Result<()> {
        if self.bound(tx, digest)? {
            return Ok(());
        }
        // A pre-offer upload has no binding. Accept only references already
        // kept by this person's own session, never loose blobs or agent rows.
        ensure!(self.legacy, "no binding");
        let mut stmt = tx.prepare(
            "SELECT body FROM service_prompt_more WHERE session=?1 AND instr(body,?2)>0
          UNION ALL SELECT body FROM service_drafts WHERE session=?1 AND instr(body,?2)>0",
        )?;
        let mut rows = stmt.query((&self.session, digest.as_bytes()))?;
        while let Some(row) = rows.next()? {
            let body: uploads::More = serde_json::from_slice(row.get_ref(0)?.as_blob()?)?;
            if body.content.iter().flatten().any(|p| p.digest == digest) {
                return Ok(());
            }
        }
        anyhow::bail!("no binding")
    }
}
