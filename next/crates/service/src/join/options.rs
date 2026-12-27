//! Preferences survive workers. Only the current worker's configuration
//! proves what a prompt will use. A command ACK means queued.
use super::*;
use machine_link::View;
use rusqlite::{OptionalExtension, Transaction};
use serde_json::Map;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_options(
 session TEXT NOT NULL, name TEXT NOT NULL, initial TEXT, desired TEXT NOT NULL,
 revision INTEGER NOT NULL, sent TEXT, sent_revision INTEGER, after_seq INTEGER, PRIMARY KEY(session,name)
 ) STRICT;",
    )?;
    Ok(())
}

pub(super) fn create(
    tx: &Transaction<'_>,
    session: &str,
    initial: &Map<String, Value>,
) -> Result<()> {
    for (name, value) in initial {
        tx.execute(
            &format!(
                "INSERT INTO {}(session,name,initial,desired,revision)
             VALUES(?1,?2,?3,?3,1)",
                table(name)
            ),
            (session, name, value.to_string()),
        )?;
    }
    Ok(())
}

fn table(name: &str) -> &'static str {
    if name == modes::OPTION {
        "service_modes"
    } else {
        "service_options"
    }
}

fn valid(value: &Value) -> bool {
    value.is_boolean()
        || value.as_str().is_some_and(|s| {
            !s.trim().is_empty() && s.len() <= 256 && !s.contains(char::is_control)
        })
}

// Both tables have the same columns.
const ALL: &str = "(SELECT * FROM service_modes UNION ALL SELECT * FROM service_options)";

fn desired(
    tx: &Transaction<'_>,
    session: &str,
    initial: bool,
    from: &str,
) -> Result<Map<String, Value>> {
    let mut stmt = tx.prepare(&format!(
        "SELECT name,CASE WHEN ?2 THEN initial ELSE desired END
         FROM {from} WHERE session=?1"
    ))?;
    let mut rows = stmt.query((session, initial))?;
    let mut out = Map::new();
    while let Some(row) = rows.next()? {
        if let Some(text) = row.get::<_, Option<String>>(1)? {
            let value: Value = serde_json::from_str(&text)?;
            let name: String = row.get(0)?;
            ensure!(
                matches!(
                    name.as_str(),
                    modes::OPTION | "model" | "reasoning_effort" | "thought_level"
                ) && valid(&value),
                "invalid stored option"
            );
            out.insert(name, value);
        }
    }
    Ok(out)
}

impl Joined {
    pub(crate) fn with_options(mut self, on: bool) -> Self {
        self.session_options = on;
        self
    }
    fn option_name(&self, caller: &Principal, reg: &Registration, name: &str) -> Result<String> {
        if name == modes::OPTION {
            return self.mode_option(caller, reg);
        }
        ensure!(
            self.session_options,
            "not accepted: session options unavailable"
        );
        ensure!(
            caller.signed_in() && caller == &reg.owner,
            "person required"
        );
        self.check_provider(reg)?;
        let effort = match self.provider_kinds.get(&reg.digest) {
            Some(ProviderKind::Codex) => "reasoning_effort",
            Some(ProviderKind::Antigravity) => "thought_level",
            _ => bail!("not accepted: options unavailable for provider"),
        };
        match name {
            "model" => Ok(name.into()),
            n if n == "effort" || n == effort => Ok(effort.into()),
            _ => bail!("not accepted: unknown session option"),
        }
    }
    pub(super) fn creation_options(
        &self,
        caller: &Principal,
        reg: &Registration,
        c: &Create,
    ) -> Result<Map<String, Value>> {
        let mut map = Map::new();
        for (name, value) in [
            (modes::OPTION, c.mode.as_ref()),
            ("model", c.model.as_ref()),
            ("effort", c.effort.as_ref()),
        ] {
            if let Some(s) = value {
                let value = json!(s);
                ensure!(valid(&value), "not accepted: invalid option value");
                let name = self.option_name(caller, reg, name)?;
                if name == modes::OPTION {
                    self.db
                        .read_with(|tx| modes::check(tx, &c.session, &value))?;
                }
                map.insert(name, value);
            }
        }
        if self.find_registration(&c.session)?.is_some() {
            ensure!(
                self.db.read_with(|tx| desired(tx, &c.session, true, ALL))? == map,
                "operation conflict"
            );
        }
        Ok(map)
    }
    pub(super) fn store_option(&self, caller: &Principal, q: &SetOption) -> Result<Response> {
        let s = &q.session;
        let reg = self.registration(s)?;
        let name = self.option_name(caller, &reg, &q.option)?;
        ensure!(!self.db.needs_review(), "review required");
        ensure!(valid(&q.value), "not accepted: invalid option value");
        let by = serde_json::to_vec(&("set_option", caller, q))?;
        self.db.write_with(|tx| {
            if let Some(prior) = tx
                .query_row(
                    "SELECT principal FROM service_reviews WHERE session=? AND operation=?",
                    (s, &q.operation),
                    |r| r.get::<_, Vec<u8>>(0),
                )
                .optional()?
            {
                ensure!(by == prior, "operation conflict");
                return Ok(());
            }
            ensure!(
                !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                    (s, command(&q.operation)),
                    |r| r.get::<_, bool>(0)
                )?,
                "operation conflict"
            );
            if name == modes::OPTION {
                modes::check(tx, s, &q.value)?;
            }
            tx.execute(
                "INSERT INTO service_reviews VALUES(?,?,'set_option',?)",
                (s, &q.operation, by),
            )?;
            tx.execute(
                &format!(
                    "INSERT INTO {}(session,name,desired,revision) VALUES(?,?,?,1)
 ON CONFLICT(session,name) DO UPDATE SET desired=excluded.desired,revision=revision+1",
                    table(&name)
                ),
                (s, &name, q.value.to_string()),
            )?;
            summary::record(tx, s, (self.now)(), None)
        })?;
        self.changed(s);
        self.wake_dispatch();
        Ok(Response::Stored(Stored {
            tag: StoredTag::Stored,
            operation: q.operation.clone(),
            session: s.clone(),
        }))
    }
    pub(super) fn initial_options(&self, s: &str) -> Result<Option<Map<String, Value>>> {
        let options = self
            .db
            .read_with(|tx| desired(tx, s, false, "service_options"))?;
        if options.is_empty() {
            return Ok(None);
        }
        ensure!(self.session_options, "options disabled");
        Ok(Some(options))
    }
    pub(super) fn option_issue(&self, row: &mut Summary) -> Result<()> {
        if row.issue.is_some() {
            return Ok(());
        }
        let waiting = self.db.read_with(|tx| {
            let Some(v) = machine::view(tx, &row.session)? else {
                return Ok(None);
            };
            if v.exited || v.ready.is_none() {
                return Ok(None);
            }
            pending(tx, &v)
        })?;
        if let Some(change) = waiting {
            row.issue = Some(InputIssue {
                input_id: "options".into(),
                state: IssueState::Waiting,
                reason: if change.missing {
                    "The worker does not offer the chosen access mode. Choose another one."
                } else if change.name == modes::OPTION {
                    "Waiting for the worker to confirm the access mode before the next prompt."
                } else {
                    "Waiting for the worker to confirm model and effort before the next prompt."
                }
                .into(),
            });
        }
        Ok(())
    }
    pub(super) fn prepare_option(
        &self,
        v: &View,
    ) -> Result<Option<machine_wire::CoreCommand>, machine_link::Error> {
        let Some(change) = self
            .db
            .read_with(|tx| pending(tx, v))
            .map_err(|_| machine_link::Error::Storage)?
        else {
            return Ok(None);
        };
        let worker = v
            .binding
            .worker
            .as_deref()
            .ok_or(machine_link::Error::Busy)?;
        // A stored mode holds the prompt even when the choice is switched off.
        if !change.send || (!self.session_options && change.name != modes::OPTION) {
            return Err(machine_link::Error::Busy);
        }
        let s = &v.binding.launch.session_id;
        // Commit the single use of this revision before writing. Loss of
        // the line leaves a visible wait until evidence or a person's edit.
        let command_id = self
            .db
            .write_with(|tx| {
                ensure!(machine::view(tx, s)?.as_ref() == Some(v), "stale worker");
                let updated = tx.execute(
                    &format!(
                        "UPDATE {} SET sent=?,sent_revision=revision,after_seq=?
                 WHERE session=? AND name=? AND revision=? AND (sent IS NOT ? OR sent_revision IS NOT revision)",
                        table(&change.name)
                    ),
                    (worker, v.position, s, &change.name, change.revision, worker),
                )?;
                ensure!(updated == 1, "stale preference");
                Ok(
                    tx.query_row("SELECT 'option:'||lower(hex(randomblob(16)))", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .map_err(|_| machine_link::Error::Busy)?;
        Ok(Some(machine_wire::CoreCommand::SetConfigOption {
            session_id: s.clone(),
            command_id,
            config_id: change.name,
            value: change.value,
        }))
    }
}

pub(super) struct Change {
    name: String,
    value: Value,
    revision: u64,
    send: bool,
    missing: bool,
}
pub(super) fn pending(tx: &Transaction<'_>, v: &View) -> Result<Option<Change>> {
    let s = &v.binding.launch.session_id;
    let options = desired(tx, s, false, ALL)?;
    if options.is_empty() {
        return Ok(None);
    }
    let worker = v.binding.worker.as_deref().context("no worker")?;
    let position = transcript::Stream::new(s, worker)?.position(tx)?;
    let caught_up = position.through == position.observed && position.through == v.position;
    let latest = tx.query_row(
        "SELECT f.seq,e.frame FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
         WHERE f.session=? AND f.epoch=? AND f.kind='config_options' ORDER BY f.position DESC LIMIT 1",
        (s, worker), |r|Ok((r.get::<_,u64>(0)?,r.get::<_,String>(1)?))
    ).optional()?;
    let (seq, frame) = latest.unwrap_or_default();
    let frame: Value = serde_json::from_str(&frame).unwrap_or_default();
    for (name, value) in options {
        let (revision, same_worker, after, same_revision) = tx.query_row(
            &format!(
                "SELECT revision,sent IS ?,coalesce(after_seq,0),sent_revision IS revision FROM {}
             WHERE session=? AND name=?",
                table(&name)
            ),
            (worker, s, &name),
            |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, u64>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            },
        )?;
        let found = frame["frame"]["event"]["options"]
            .as_array()
            .and_then(|list| list.iter().find(|o| o["id"] == name));
        // Even if a person reselects the old value, a report preceding
        // the previous write cannot confirm that it is still in effect.
        if caught_up
            && found.is_some_and(|o| o["currentValue"] == value)
            && (!same_worker || seq > after)
        {
            continue;
        }
        let missing = name == modes::OPTION && found.is_some_and(|o| !modes::offers(o, &value));
        return Ok(Some(Change {
            name,
            value,
            revision,
            send: caught_up && !(same_worker && same_revision) && found.is_some() && !missing,
            missing,
        }));
    }
    Ok(None)
}
