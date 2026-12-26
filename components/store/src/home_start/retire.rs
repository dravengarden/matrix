//! Emergency withdrawal when the ledger and external proof no longer
//! agree. This can only *close* admission. It never picks a copy, resets
//! a witness, or writes a domain. The normal origin and settlement
//! protocols and a new comparison must all succeed before another seal.
use super::closure::boundary;
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retirement {
    home: String,
    epoch: i64,
    generation: Option<String>,
    proof: Option<String>,
    witness: Option<String>,
    pin: Option<String>,
}

fn file_digest(path: &Path) -> Result<Option<String>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(crate::digest::hex_sha256(&bytes))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn recorded(db: &Connection, digest: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_start_retired WHERE digest=?)",
        [digest],
        |r| r.get(0),
    )?)
}

pub(super) fn permits(db: &Connection, digest: &str, generation: &str) -> Result<bool> {
    let text: String = db.query_row(
        "SELECT evidence FROM core_start_retired WHERE digest=?",
        [digest],
        |r| r.get(0),
    )?;
    let review: Retirement = serde_json::from_str(&text)?;
    Ok(review.generation.as_deref() != Some(generation))
}

impl Home<'_> {
    /// Evidence to show before a person retires an unusable closure.
    pub fn retirement(&self) -> Result<Retirement> {
        let db = database(&self.dir.join("home.sqlite3"))?;
        let tx = db.unchecked_transaction()?;
        let saved = if crate::file_origin::has_table(&tx, "core_start_proof")? {
            record(&tx)?
        } else {
            None
        };
        Ok(Retirement {
            home: self.id.into(),
            epoch: epoch(&tx)?,
            generation: saved.as_ref().map(|(r, _)| r.generation.clone()),
            proof: saved
                .map(|pair| {
                    serde_json::to_vec(&pair).map(|bytes| crate::digest::hex_sha256(&bytes))
                })
                .transpose()?,
            witness: file_digest(&self.dir.join(crate::file_origin::WITNESS))?,
            pin: file_digest(&self.dir.join(PIN))?,
        })
    }

    /// Explicitly withdraw the reviewed evidence under the Controller lock.
    /// Retain the same review across retries, including after a kill.
    pub fn retire(&self, writer: &mut HomeWriter, review: &Retirement) -> Result<()> {
        self.retire_as(writer, review, ledger_format::WRITES)
    }

    pub(super) fn retire_as(
        &self,
        writer: &mut HomeWriter,
        review: &Retirement,
        writes: &[u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&HOME_START) && ledger_format::reader_floor(self.floor) >= HOME_START,
            "reader floor not established"
        );
        let evidence = serde_json::to_string(review)?;
        let digest = crate::digest::hex_sha256(evidence.as_bytes());
        let pin = Pin {
            digest: digest.clone(),
            withdrawn: true,
        };
        let mut current = self.retirement()?;
        let retry = self.pin().ok().flatten().as_ref() == Some(&pin);
        if retry {
            let db = database(&self.dir.join("home.sqlite3"))?;
            if crate::file_origin::has_table(&db, "core_start_retired")? && recorded(&db, &digest)?
            {
                return Ok(());
            }
            current.pin.clone_from(&review.pin);
        }
        ensure!(&current == review, "closure evidence changed");
        writer.install_core::<Proof>()?;
        writer.core::<Proof, _>(|tx| self.check_writer(tx))?;
        boundary("before retirement pin")?;
        pin.publish(self.dir)?;
        boundary("after retirement pin")?;
        writer.core::<Proof, _>(|tx| {
            ledger_format::mark_as(tx, self.floor, HOME_START, writes)?;
            tx.execute(
                "INSERT INTO core_start_retired VALUES(?,?,
                (SELECT record FROM core_start_proof WHERE singleton=1))",
                [digest, evidence],
            )?;
            tx.execute("DELETE FROM core_start_proof WHERE singleton=1", [])?;
            boundary("before retirement commit")
        })?;
        boundary("after retirement commit")
    }
}
