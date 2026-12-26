//! Emergency withdrawal when the ledger and external proof no longer
//! agree. This can only *close* admission. It never picks a copy, resets
//! a witness, or writes a domain. The normal origin and settlement
//! protocols and a new comparison must all succeed before another seal.
use super::closure::boundary;
use super::*;
use crate::store::{Keep, confirm_choice, present_choice, session_marks, write_copy};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retirement {
    home: String,
    epoch: i64,
    generation: Option<String>,
    witness: Option<Vec<u8>>,
    pin: Option<Vec<u8>>,
    main: Value,
    ledger: Value,
    auth: Value,
}

impl Retirement {
    fn accept(&self) -> Result<String> {
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(&(
            "start", self,
        ))?))
    }

    /// Review closure evidence only. Each domain still needs its own settlement.
    pub fn shown(&self) -> Result<Value> {
        let digest = |bytes: &Option<Vec<u8>>| bytes.as_deref().map(crate::digest::hex_sha256);
        let mut shown = json!({
            "reason": "The external evidence and the Home closure need review.",
            "files": {"witness": digest(&self.witness), "pin": digest(&self.pin), "auth": self.auth},
        });
        let mut home = json!({
            "rows": self.ledger,
            "text": "Retain the Home proof as a required baseline for the next comparison.",
            "loses": ["permission to start"],
        });
        if self.generation.is_none() {
            home["refused"] = "This ledger has no closure to retain.".into();
        }
        present_choice(
            &mut shown,
            self.accept()?,
            "Both files stay intact. Recheck file origins and settle each disputed domain before sealing again.",
            json!({"rows": self.main,
                "text": "Withdraw the closure and compare again from Main.",
                "loses": ["permission to start", "the previous closure as a required baseline"]}),
            home,
        );
        Ok(shown)
    }
}

fn origin(db: &Connection) -> Result<Value> {
    let (count, run, restored): (i64, String, i64) = db.query_row(
        "SELECT count,run,(SELECT coalesce(max(epoch),0) FROM file_restores) FROM file_start WHERE id=1",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(json!({"count": count, "run": run, "restored": restored}))
}

fn contents(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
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

pub(super) fn permits(db: &Connection, digest: &str, new: &Record) -> Result<bool> {
    let (text, previous): (String, Option<String>) = db.query_row(
        "SELECT evidence,previous FROM core_start_retired WHERE digest=?",
        [digest],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let evidence: Value = serde_json::from_str(&text)?;
    let choice = &evidence["choice"];
    let review: Retirement = serde_json::from_value(evidence["review"].clone())?;
    ensure!(
        choice["accept"] == review.accept()?
            && choice["generation"] == json!(review.generation)
            && crate::digest::hex_sha256(&serde_json::to_vec(&(
                &choice["keep"],
                &choice["accept"]
            ))?) == digest,
        "retirement evidence changed"
    );
    if choice["generation"] == new.generation {
        return Ok(false);
    }
    match choice["keep"].as_str() {
        Some("main") => Ok(true),
        Some("home") => {
            let old: Record = serde_json::from_str(&previous.context("missing retained closure")?)?;
            Ok(evidence["review"]["ledger"]["closure"][0] == json!(old)
                && old.home == new.home
                && old.epoch <= new.epoch
                && old.minimum <= new.minimum
                && old.moves == new.moves
                && sessions_match(db, &old.sessions)?)
        }
        _ => Ok(false),
    }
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
        let handled: Option<Value> = if saved.is_some() {
            let text: String = tx.query_row(
                "SELECT handled FROM core_start_proof WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            Some(serde_json::from_str(&text)?)
        } else {
            None
        };
        let owners = session_owners(&tx)?;
        let actors = active_owners(&owners);
        let main = database(self.main)?;
        let main = main.unchecked_transaction()?;
        let (matched, mut unmatched) = session_marks::closure_sessions(&main, &actors)?;
        let remaining = unmatched.len();
        unmatched.extend(session_marks::orphan_marks(&main)?);
        let previous = saved.iter().flat_map(|(record, _)| record.sessions.keys());
        for id in actors.keys().chain(previous) {
            if !matched.contains_key(id) {
                unmatched.entry(id.clone()).or_default();
            }
        }
        let unmatched: Vec<_> = unmatched
            .into_iter()
            .map(|(id, mark)| json!({"id":id, "mark":mark, "owner":owners.get(&id)}))
            .collect();
        let moves = generations(&tx, self.domains, &Marks::Compare);
        let mut readable = BTreeMap::new();
        let mut errors = BTreeMap::new();
        if moves.is_err() {
            for &name in self.domains {
                match generation(&tx, name, &Marks::Compare) {
                    Ok(mark) => {
                        readable.insert(name, mark);
                    }
                    Err(error) => {
                        errors.insert(name, format!("{error:#}"));
                    }
                }
            }
        }
        Ok(Retirement {
            main: json!({"origin": origin(&main)?, "matched": matched, "remaining": remaining,
                "unmatched": unmatched}),
            ledger: json!({"origin": origin(&tx)?, "epoch": epoch(&tx)?, "owners": owners,
                "moves": moves.as_ref().map_or_else(|_| json!(readable), |m| json!(m)),
                "move_errors": errors, "reason":moves.as_ref().err().map(|e|format!("{e:#}")),
                "incomplete": moves.is_err(), "closure": saved, "handled":handled}),
            auth: origin(&database(self.auth)?)?,
            home: self.id.into(),
            epoch: epoch(&tx)?,
            generation: saved.as_ref().map(|(r, _)| r.generation.clone()),
            witness: contents(&self.dir.join(crate::file_origin::WITNESS))?,
            pin: contents(&self.dir.join(PIN))?,
        })
    }

    /// Explicitly withdraw the reviewed evidence under the Controller lock.
    /// Retain the same review across retries, including after a kill.
    pub fn retire(
        &self,
        writer: &mut HomeWriter,
        review: &Retirement,
        keep: Keep,
        accept: &str,
    ) -> Result<()> {
        self.retire_as(writer, review, keep, accept, ledger_format::WRITES)
    }

    pub(super) fn retire_as(
        &self,
        writer: &mut HomeWriter,
        review: &Retirement,
        keep: Keep,
        accept: &str,
        writes: &[u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&HOME_START) && ledger_format::reader_floor(self.floor) >= HOME_START,
            "reader floor not established"
        );
        let choice = confirm_choice(
            "closure records",
            keep,
            review.generation.as_deref(),
            &review.accept()?,
            accept,
        )?;
        ensure!(
            keep == Keep::Main || review.generation.is_some(),
            "missing Home closure"
        );
        // Decision time is not part of the idempotency key.
        let digest = crate::digest::hex_sha256(&serde_json::to_vec(&(keep, accept))?);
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
        // Use the same private, synced copy as other settlements. Also
        // retain the original in the ledger before replacing the pin. Even
        // after a fresh review or expiry of the file the old bytes survive.
        let mut copy = choice.clone();
        copy["domain"] = Proof::NAME.into();
        copy["review"] = json!(review);
        let path = write_copy(self.dir, Proof::NAME, copy)?;
        let evidence = json!({"choice":choice, "review":review, "both_sides":path}).to_string();
        writer.install_core::<Proof>()?;
        let pending = format!("pending:{digest}");
        writer.core::<Proof, _>(|tx| {
            self.check_writer(tx)?;
            ledger_format::mark_as(tx, self.floor, HOME_START, writes)?;
            tx.execute(
                "INSERT INTO core_start_retired VALUES(?,?,
                (SELECT record FROM core_start_proof WHERE singleton=1))
                ON CONFLICT(digest) DO NOTHING",
                [&pending, &evidence],
            )?;
            let stored: String = tx.query_row(
                "SELECT evidence FROM core_start_retired WHERE digest=?",
                [&pending],
                |r| r.get(0),
            )?;
            let saved: Value = serde_json::from_str(&stored)?;
            ensure!(
                saved["review"] == json!(review)
                    && saved["choice"]["keep"] == json!(keep)
                    && saved["choice"]["accept"] == accept,
                "different staged retirement"
            );
            Ok(())
        })?;
        boundary("before retirement pin")?;
        pin.publish(self.dir)?;
        boundary("after retirement pin")?;
        writer.core::<Proof, _>(|tx| {
            ensure!(
                tx.execute(
                    "UPDATE core_start_retired SET digest=? WHERE digest=?",
                    [digest, pending]
                )? == 1,
                "missing retirement evidence"
            );
            tx.execute("DELETE FROM core_start_proof WHERE singleton=1", [])?;
            boundary("before retirement commit")
        })?;
        boundary("after retirement commit")
    }
}
