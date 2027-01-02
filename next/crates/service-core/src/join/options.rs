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
 ) STRICT;
 -- The changes a worker still has before it, in the order they were sent.
 -- repeated: a report of this value can still come from before the change.
 -- again: sent more than once, so a failure does not say which one it was.
 CREATE TABLE IF NOT EXISTS service_changes(
 id INTEGER PRIMARY KEY, session TEXT NOT NULL, worker TEXT NOT NULL, name TEXT NOT NULL,
 value TEXT NOT NULL, after_seq INTEGER NOT NULL, repeated INTEGER NOT NULL,
 again INTEGER NOT NULL DEFAULT 0
 ) STRICT;
 CREATE INDEX IF NOT EXISTS service_change_order ON service_changes(session,name,id);",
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

pub(super) fn valid(value: &Value) -> bool {
    value.is_boolean()
        || value.as_str().is_some_and(|s| {
            !s.trim().is_empty() && s.len() <= 256 && !s.contains(char::is_control)
        })
}

// Both tables have the same columns.
const ALL: &str = "(SELECT * FROM service_modes UNION ALL SELECT * FROM service_options)";

/// Another option that a worker offers, such as `fast`. Release 44 only reads
/// them, so that the release before the first one that writes them can open
/// what it finds. What decides on access has its own table and its own rule.
fn other(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && (!name.ends_with(modes::OPTION) || name == "fast_mode")
}

pub(super) fn stored(name: &str, text: &str) -> Result<Value> {
    let value: Value = serde_json::from_str(text)?;

    ensure!(
        (matches!(
            name,
            modes::OPTION | "model" | "reasoning_effort" | "thought_level"
        ) || other(name))
            && valid(&value),
        "invalid stored option"
    );
    Ok(value)
}

pub(super) fn desired(
    tx: &Transaction<'_>,
    session: &str,
    initial: bool,
    from: &str,
) -> Result<Map<String, Value>> {
    let mut stmt = tx.prepare_cached(&format!(
        "SELECT name,CASE WHEN ?2 THEN initial ELSE desired END
         FROM {from} WHERE session=?1"
    ))?;
    let mut rows = stmt.query((session, initial))?;
    let mut out = Map::new();
    while let Some(row) = rows.next()? {
        if let Some(text) = row.get::<_, Option<String>>(1)? {
            let name: String = row.get(0)?;
            let value = stored(&name, &text)?;
            out.insert(name, value);
        }
    }
    Ok(out)
}

// Check both the receipt and the actual launch map in the same snapshot.
// Children admitted before model checks have no row. Keep the exact saved
// options for them even if their rules omit or disagree with the model.
pub(super) fn launch_options(tx: &Transaction<'_>, s: &str) -> Result<Map<String, Value>> {
    let options = desired(tx, s, false, "service_options")?;
    let contract: Option<Option<String>> = tx
        .query_row(
            "SELECT preset FROM agent_call_models WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(admitted) = contract {
        let reg = Joined::registration_in(tx, s)?.context("missing child")?;
        let pin = call_presets::read(tx, s, &reg.provider)?;
        ensure!(
            admitted.as_deref() == pin.map(|p| p.id),
            calls::PresetDenied
        );
        let initial = desired(tx, s, true, "service_options")?;
        if let Some(pin) = pin {
            for map in [&initial, &options] {
                ensure!(
                    map.get("model") == Some(&json!(pin.model))
                        && map.get(pin.key) == Some(&json!(pin.effort)),
                    calls::PresetDenied
                );
            }
        } else {
            // Calls with session options disabled have no model override.
            ensure!(
                !initial.contains_key("model") && !options.contains_key("model"),
                calls::PresetDenied
            );
        }
    }
    Ok(options)
}

pub(super) const NOTHING_BACK: &str = "not accepted: nothing to go back to: a message was sent since the change, or only the access mode changed, which is for a person";

/// The model and the effort that the worker reports, where another one waits
/// for the next message. What went to the worker already is not among them.
/// While a message is prepared its settings go one after another, so then
/// nothing goes back: the message would leave with a pair that nobody chose.
fn replaced(tx: &Transaction<'_>, s: &str) -> Result<Vec<(String, Value)>> {
    let preparing: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_options o JOIN service_runs r ON r.session=o.session AND r.worker=o.sent
         WHERE o.session=? AND NOT EXISTS(SELECT 1 FROM service_begin b
           WHERE b.session=o.session AND b.worker=o.sent AND b.position>o.after_seq))",
        [s],
        |r| r.get(0),
    )?;
    ensure!(!preparing, NOTHING_BACK);
    let reported = summary::latest(tx, s, "config_options")?.unwrap_or_default();
    let mut stmt = tx.prepare(
        "SELECT name,desired FROM service_options
         WHERE session=? AND sent_revision IS NOT revision ORDER BY name",
    )?;
    let rows = stmt
        .query_map([s], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    let mut back = Vec::new();
    for (name, wish) in rows {
        let wish = stored(&name, &wish)?;
        let now = reported["options"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| o["id"] == name.as_str())
            .map(|o| o["currentValue"].clone());
        if let Some(now) = now
            && valid(&now)
            && now != wish
        {
            back.push((name, now));
        }
    }
    Ok(back)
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
            Some(
                ProviderKind::PiOpenAi
                | ProviderKind::Grok
                | ProviderKind::DeepSeek
                | ProviderKind::Codex,
            ) => "reasoning_effort",
            Some(ProviderKind::Claude) if self.own_claude(&reg.provider, Some(&reg.digest)) => {
                "reasoning_effort"
            }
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
                let name = if caller.automated() {
                    // Its access is read-only. Its model is the one of the
                    // approved plan, and never one that only a person picks.
                    control::create::admitted(
                        &reg.provider,
                        c.model.as_deref(),
                        c.effort.as_deref(),
                    )?;
                    ensure!(
                        caller == &reg.owner
                            && reg.provider == "codex"
                            && if name == modes::OPTION {
                                self.access_modes && s == "read-only"
                            } else {
                                self.session_options
                            },
                        "invalid automation option"
                    );
                    match name {
                        "effort" => "reasoning_effort".into(),
                        name => name.to_owned(),
                    }
                } else {
                    self.option_name(caller, reg, name)?
                };
                if name == modes::OPTION {
                    self.db
                        .read_with(|tx| modes::check(tx, &c.session, &reg.provider, &value))?;
                }
                map.insert(name, value);
            }
        }
        let saved = match self.find_registration(&c.session)? {
            Some(_) => Some(self.db.read_with(|tx| desired(tx, &c.session, true, ALL))?),
            None => None,
        };
        if self.session_options
            && self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Antigravity)
        {
            models::complete(&mut map, saved.as_ref());
        }
        if let Some(saved) = saved {
            ensure!(saved == map, "operation conflict");
        }
        Ok(map)
    }
    pub(super) fn store_option(&self, caller: &Principal, q: &SetOption) -> Result<Response> {
        self.store_option_with(caller, q, None)
    }

    /// With the receipt of the session that asked for it.
    pub(super) fn store_option_with(
        &self,
        caller: &Principal,
        q: &SetOption,
        order: Option<&control::Order>,
    ) -> Result<Response> {
        let s = &q.session;
        let reg = self.registration(s)?;
        self.check_person(caller, s)?;
        self.still_open(s, &q.operation)?;
        let name = self.option_name(caller, &reg, &q.option)?;
        ensure!(valid(&q.value), "not accepted: invalid option value");
        let agent = order.map(control::Order::by);
        let by = agent.as_ref().unwrap_or(caller);
        self.store_once(by, ("set_option", &q.operation, s), q, |tx| {
            if order.is_some() {
                control::create::may_choose(tx, &reg.provider, s, &name, &q.value)?;
            }
            if name != modes::OPTION {
                ensure!(
                    profiles::allows_override(tx, s)?,
                    "not accepted: agent options are fixed"
                );
            }
            if name == modes::OPTION {
                ensure!(
                    q.value == "read-only"
                        || !calls::image_child(tx, s)? && !calls::rounds::reads(tx, s)?,
                    "not accepted: this session is read-only"
                );
                modes::check(tx, s, &reg.provider, &q.value)?;
            }
            tx.execute(
                &format!(
                    "INSERT INTO {}(session,name,desired,revision) VALUES(?,?,?,1)
 ON CONFLICT(session,name) DO UPDATE SET desired=excluded.desired,revision=revision+1",
                    table(&name)
                ),
                (s, &name, q.value.to_string()),
            )?;
            summary::record(tx, s, (self.now)(), None)?;
            order.map_or(Ok(()), |order| {
                order.save(tx, self, s, &q.operation, (self.now)())
            })
        })
    }
    /// Back: what the worker still uses, instead of what was chosen since the
    /// last message. All of it in one write. The access mode is for a person.
    pub(super) fn restore_options(&self, s: &str, id: &str, order: &control::Order) -> Result<()> {
        let reg = self.registration(s)?;
        self.check_person(&reg.owner, s)?;
        self.still_open(s, id)?;
        ensure!(
            self.session_options,
            "not accepted: session options unavailable"
        );
        self.check_provider(&reg)?;
        ensure!(!self.db.needs_review(), "review required");
        self.db.write_with(|tx| {
            ensure!(
                profiles::allows_override(tx, s)?,
                "not accepted: agent options are fixed"
            );
            let back = replaced(tx, s)?;
            ensure!(!back.is_empty(), NOTHING_BACK);
            let by = order.by();
            for (n, (name, value)) in back.iter().enumerate() {
                let operation = if n == 0 {
                    id.into()
                } else {
                    format!("{id}-{n}")
                };
                let wish = SetOption {
                    tag: SetOptionTag::SetOption,
                    operation: operation.clone(),
                    session: s.into(),
                    option: name.clone(),
                    value: value.clone(),
                };
                Self::once_in(
                    tx,
                    &by,
                    ("set_option", &wish.operation, &wish.session),
                    &wish,
                    |tx| {
                        tx.execute(
                            "UPDATE service_options SET desired=?,revision=revision+1
 WHERE session=? AND name=?",
                            (value.to_string(), s, name),
                        )?;
                        Ok(())
                    },
                )?;
            }
            // Only together are they what the worker has.
            for (name, value) in &back {
                control::create::may_choose(tx, &reg.provider, s, name, value)?;
            }
            summary::record(tx, s, (self.now)(), None)?;
            order.save(tx, self, s, id, (self.now)())
        })?;
        self.changed(s);
        self.wake_dispatch();
        Ok(())
    }

    // The worker only receives stored choices before a prompt. Keep its
    // reported currentValue intact, including for the admission check.
    pub(super) fn describe_choices(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        options: &mut Value,
    ) -> Result<()> {
        let Some(items) = options.as_array_mut() else {
            return Ok(());
        };
        let saved = if self.session_options {
            desired(tx, session, false, "service_options")?
        } else {
            Map::new()
        };
        let reg = Self::registration_in(tx, session)?;
        let provider = reg.as_ref().map_or("", |r| r.provider.as_str());
        for item in items.iter_mut().filter_map(Value::as_object_mut) {
            item.remove("nextValue");
            if let Some(name) = item.get("id").and_then(Value::as_str)
                && let Some((_, value)) =
                    (saved.iter()).find(|(saved, _)| modes::wire_name(provider, saved) == name)
            {
                item.insert("nextValue".into(), value.clone());
            }
        }
        // A full legacy summary must not lose its picker just because
        // annotating the choices would exceed the wire limit.
        if !saved.is_empty() && serde_json::to_vec(items)?.len() > 8192 {
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                item.remove("nextValue");
            }
        }
        Ok(())
    }
    pub(super) fn initial_options(&self, s: &str) -> Result<Option<Map<String, Value>>> {
        let options = self.db.read_with(|tx| {
            let options = launch_options(tx, s)?;
            let reg = Self::registration_in(tx, s)?;
            let provider = reg.as_ref().map_or("", |r| r.provider.as_str());
            Ok(options
                .into_iter()
                .map(|(name, value)| (modes::wire_name(provider, &name).to_owned(), value))
                .collect::<Map<_, _>>())
        })?;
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
                reason: match change {
                    OptionWait::ImageMismatch => "The picture session does not match its fixed read-only settings.",
                    OptionWait::Change(change) if change.missing && change.name == modes::OPTION =>
                        "The worker does not offer the chosen access mode. Choose another one.",
                    OptionWait::Change(change) if change.missing && change.name == "model" =>
                        "The worker does not offer the chosen model. Nothing was sent. Choose another model.",
                    OptionWait::Change(change) if change.missing =>
                        "The chosen model does not offer this effort. Nothing was sent. Choose another effort.",
                    OptionWait::Change(change) if change.behind =>
                        "The worker has not answered an earlier change yet. If this stays, choose another value, or end and resume the session.",
                    OptionWait::Change(change) if change.name == modes::OPTION =>
                        "Waiting for the worker to confirm the access mode before the next prompt.",
                    OptionWait::Change(_) => "Waiting for the worker to confirm model and effort before the next prompt.",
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
        let OptionWait::Change(change) = change else {
            return Err(machine_link::Error::Busy);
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
                write_change(tx, s, worker, &change, v.position)?;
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
            config_id: modes::wire_name(&v.binding.launch.provider, &change.name).to_owned(),
            value: change.value,
        }))
    }
}

pub(super) enum OptionWait {
    ImageMismatch,
    Change(Change),
}

pub(super) struct Change {
    name: String,
    value: Value,
    revision: u64,
    send: bool,
    missing: bool,
    /// The worker reports this value already.
    current: bool,
    /// Everything was sent, and an earlier change has no answer.
    behind: bool,
}

// Without the kind index SQLite can walk every text chunk since the worker
// reported its options. Start with reports, then fetch each exact frame.
// A worker gets its positions in the order of its events, so its first event
// (or the first after the change) bounds the walk. Two ordered walks merge,
// and the reader stops at the answer.
const REPORTS: &str = "SELECT f.position,f.seq,e.frame FROM service_frames f INDEXED BY service_frame_kind CROSS JOIN transcript_events e USING(session,epoch,seq)
         WHERE f.session=?1 AND f.epoch=?2 AND f.kind='config_options' AND f.position>=(SELECT position FROM service_frames WHERE session=?1 AND epoch=?2 AND seq>?3 ORDER BY seq LIMIT 1)
         UNION ALL SELECT f.position,f.seq,e.frame FROM service_frames f INDEXED BY service_frame_kind CROSS JOIN transcript_events e USING(session,epoch,seq)
         WHERE f.session=?1 AND f.epoch=?2 AND f.kind='error' AND f.position>=(SELECT position FROM service_frames WHERE session=?1 AND epoch=?2 AND seq>?3 ORDER BY seq LIMIT 1)
         ORDER BY 1";

const LATEST: &str = "SELECT f.seq,e.frame FROM service_frames f INDEXED BY service_frame_kind CROSS JOIN transcript_events e USING(session,epoch,seq)
         WHERE f.session=?1 AND f.epoch=?2 AND f.kind='config_options' AND f.position>=(SELECT position FROM service_frames WHERE session=?1 AND epoch=?2 ORDER BY seq LIMIT 1)
         ORDER BY f.position DESC LIMIT 1";

struct Sent {
    id: i64,
    value: Value,
    after: u64,
    repeated: bool,
    again: bool,
    answered: Option<u64>,
    refused: bool,
}

/// The changes sent to this worker, each with the position of its own answer.
/// A report names a value, not a change, but the worker handles the changes in
/// their order. A value that can have been reported before is therefore only an
/// answer once the change before it was answered. A value that nothing earlier
/// can report also proves that the changes before it are done or were lost.
fn sent_changes(tx: &Transaction<'_>, s: &str, worker: &str, name: &str) -> Result<Vec<Sent>> {
    let mut stmt = tx.prepare_cached(
        "SELECT id,value,after_seq,repeated,again FROM service_changes
         WHERE session=? AND name=? AND worker=? ORDER BY id",
    )?;
    let mut sent = Vec::new();
    let mut rows = stmt.query((s, name, worker))?;
    while let Some(row) = rows.next()? {
        sent.push(Sent {
            id: row.get(0)?,
            value: serde_json::from_str(&row.get::<_, String>(1)?)?,
            after: row.get(2)?,
            repeated: row.get(3)?,
            again: row.get(4)?,
            answered: None,
            refused: false,
        });
    }
    let Some(first) = sent.first() else {
        return Ok(sent);
    };
    let mut stmt = tx.prepare_cached(REPORTS)?;
    let reg = Joined::registration_in(tx, s)?;
    let name = modes::wire_name(reg.as_ref().map_or("", |r| r.provider.as_str()), name);
    let failure = format!("set {name}: ");
    let mut rows = stmt.query((s, worker, first.after))?;
    while sent.last().is_some_and(|c| c.answered.is_none())
        && let Some(row) = rows.next()?
    {
        let seq: u64 = row.get(1)?;
        let frame: Value = serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default();
        let event = &frame["frame"]["event"];
        let failed = event["message"]
            .as_str()
            .is_some_and(|m| m.starts_with(&failure));
        let reported = option(event, name);
        let from = sent
            .iter()
            .rposition(|c| c.answered.is_some())
            .map_or(0, |i| i + 1);
        for (n, change) in sent[from..].iter_mut().enumerate() {
            let next = n == 0;
            let confirmed =
                reported.is_some_and(|o| confirms(o, &change.value)) && (next || !change.repeated);
            if seq > change.after && (confirmed || failed && next && !change.again) {
                change.answered = Some(seq);
                change.refused = !confirmed;
                break;
            }
        }
    }
    Ok(sent)
}

/// Whether this worker refused an option. It stays so until the next prompt.
pub(super) fn refused(tx: &Transaction<'_>, s: &str) -> Result<bool> {
    let Some(worker) = machine::view(tx, s)?.and_then(|v| v.binding.worker) else {
        return Ok(false);
    };
    for option in saved(tx, s)?.0 {
        let sent = sent_changes(tx, s, &worker, &option.name)?;
        if sent.iter().any(|change| change.refused) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn write_change(
    tx: &Transaction<'_>,
    s: &str,
    worker: &str,
    change: &Change,
    position: u64,
) -> Result<()> {
    let sent = sent_changes(tx, s, worker, &change.name)?;
    let done = sent
        .iter()
        .rfind(|c| c.answered.is_some())
        .map_or(0, |c| c.id);
    tx.execute(
        "DELETE FROM service_changes WHERE session=? AND name=? AND (worker<>? OR id<=?)",
        (s, &change.name, worker, done),
    )?;
    let open: Vec<_> = sent.iter().filter(|c| c.id > done).collect();
    // The same value once more: an answer to either is one to both.
    if let Some(last) = open.last().filter(|c| c.value == change.value) {
        tx.execute("UPDATE service_changes SET again=1 WHERE id=?", [last.id])?;
        return Ok(());
    }
    tx.execute(
        "INSERT INTO service_changes(session,worker,name,value,after_seq,repeated)
         VALUES(?,?,?,?,?,?)",
        (
            s,
            worker,
            &change.name,
            change.value.to_string(),
            position,
            change.current || open.iter().any(|c| c.value == change.value),
        ),
    )?;
    Ok(())
}

fn option<'a>(event: &'a Value, name: &str) -> Option<&'a Value> {
    event["options"]
        .as_array()?
        .iter()
        .find(|o| o["id"] == name)
}
/// The worker of Claude can name a chosen model by another exact spelling, and
/// says so itself. The rule of `native_configuration` of the worker.
fn confirms(option: &Value, wanted: &Value) -> bool {
    let current = &option["currentValue"];
    let same = &option["_meta"]["cowboy.dev/configuration-equivalence"];
    current == wanted
        || same["schema"] == 1
            && current.is_string()
            && same["value"] == *current
            && same["equivalent_values"]
                .as_array()
                .is_some_and(|all| all.len() <= 8 && all.contains(wanted))
}
/// Antigravity runs only what it lists, and an update can take a model away.
/// The prompt then waits for a person instead of running on another model.
/// Other workers may accept names that they do not list.
fn unlisted(provider: &str, option: &Value, value: &Value) -> bool {
    provider == "antigravity"
        && option["options"]
            .as_array()
            .is_some_and(|list| !list.is_empty())
        && !modes::offers(option, value)
}
/// The saved launch of an image worker, or none for any other worker.
fn image_matches(tx: &Transaction<'_>, v: &View) -> Result<Option<bool>> {
    let s = &v.binding.launch.session_id;
    let launch = &v.binding.launch;
    let Some(machine_wire::execution::LaunchBinding::Image(image)) =
        launch.execution_binding.as_deref()
    else {
        return Ok(None);
    };
    let matches = calls::images::pin(tx, s)?.is_some_and(|pin| {
        launch.provider == "codex"
            && !launch.system
            && pin.account == v.binding.account
            && pin.runs(&launch.provider_generation_digest)
            && pin.binding == *image
            && image.accepts(s, &image.machine_id, &launch.cwd)
    });
    Ok(Some(matches))
}
/// The saved options of a session: one row for each option it has.
#[derive(PartialEq)]
pub(super) struct Saved(Vec<SavedOption>);
#[derive(PartialEq)]
struct SavedOption {
    name: String,
    desired: String,
    sent: Option<String>,
    sent_revision: Option<u64>,
    after: Option<u64>,
}
pub(super) fn saved(tx: &Transaction<'_>, session: &str) -> Result<Saved> {
    // A person who selects the old value again changes nothing for a prompt,
    // so the revision alone does not count.
    let rows = tx
        .prepare_cached(&format!(
            "SELECT name,desired,sent,sent_revision,after_seq FROM {ALL} WHERE session=? ORDER BY name"
        ))?
        .query_map([session], |r| {
            Ok(SavedOption {
                name: r.get(0)?,
                desired: r.get(1)?,
                sent: r.get(2)?,
                sent_revision: r.get(3)?,
                after: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Saved(rows))
}
/// For a prompt that was claimed with confirmed options. The link proves that
/// the worker reported no other ones since, so events which are not applied
/// yet do not matter, and neither does what was sent before the claim. What a
/// person changed or the service sent since does.
pub(super) fn changed(tx: &Transaction<'_>, v: &View, claimed: &Saved) -> Result<bool> {
    Ok(
        image_matches(tx, v)? == Some(false)
            || saved(tx, &v.binding.launch.session_id)? != *claimed,
    )
}
/// A prompt is claimed, so each saved option has its answer. The answered
/// changes would be read again for every later prompt.
pub(super) fn confirmed(tx: &Transaction<'_>, v: &View) -> Result<()> {
    tx.execute(
        &format!(
            "DELETE FROM service_changes WHERE session=?1 AND worker=?2
             AND name IN (SELECT name FROM {ALL} WHERE session=?1)"
        ),
        (&v.binding.launch.session_id, &v.binding.worker),
    )?;
    Ok(())
}
pub(super) fn pending(tx: &Transaction<'_>, v: &View) -> Result<Option<OptionWait>> {
    let s = &v.binding.launch.session_id;
    let mut options = desired(tx, s, false, ALL)?;
    // ImageV1 enforces read-only at launch and rejects mode changes. Its
    // ordinary mode selector cannot confirm the managed sandbox. Require the
    // exact saved launch and keep checking every other option normally.
    if let Some(matches) = image_matches(tx, v)?
        && (!matches || options.remove(modes::OPTION) != Some(json!("read-only")))
    {
        return Ok(Some(OptionWait::ImageMismatch));
    }
    if options.is_empty() {
        return Ok(None);
    }
    let worker = v.binding.worker.as_deref().context("no worker")?;
    let position = transcript::Stream::new(s, worker)?.position(tx)?;
    let caught_up = position.through == position.observed && position.through == v.position;
    let latest = tx
        .kept_row(LATEST, (s, worker), |r| {
            Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?;
    let (seq, frame) = latest.unwrap_or_default();
    let frame: Value = serde_json::from_str(&frame).unwrap_or_default();
    for (name, value) in options {
        let (revision, same_worker, after, same_revision) = tx.kept_row(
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
        let found = option(
            &frame["frame"]["event"],
            modes::wire_name(&v.binding.launch.provider, &name),
        );
        // Even if a person reselects the old value, a report preceding
        // the previous write cannot confirm that it is still in effect,
        // and neither can one that belongs to an earlier change.
        let current = found.is_some_and(|o| confirms(o, &value));
        if caught_up
            && current
            && (!same_worker || seq > after)
            && sent_changes(tx, s, worker, &name)?
                .last()
                .is_none_or(|c| c.answered.is_some())
        {
            continue;
        }
        let missing = found.is_some_and(|o| {
            if name == modes::OPTION {
                !modes::offers(o, &value)
            } else {
                unlisted(&v.binding.launch.provider, o, &value)
            }
        });
        return Ok(Some(OptionWait::Change(Change {
            name,
            value,
            revision,
            send: caught_up && !(same_worker && same_revision) && found.is_some() && !missing,
            missing,
            current,
            behind: caught_up && current && same_worker && same_revision,
        })));
    }
    Ok(None)
}

#[test]
fn option_work_skips_unrelated_frames() -> Result<()> {
    use rusqlite::StatementStatus::VmStep;
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        tx.execute_batch(
            "INSERT INTO transcript_heads VALUES('n-a','w',50000,50000,50000,0);
             INSERT INTO transcript_heads VALUES('n-a','old',50000,50000,50000,0);
             INSERT INTO transcript_events VALUES('n-a','w',1,'first'),('n-a','w',2,'second');
             INSERT INTO service_frames VALUES('n-a',50001,'w',1,0,'config_options'),('n-a',50002,'w',2,0,'error');",
        )?;
        let work = || -> Result<_> {
            let mut latest = tx.prepare(LATEST)?;
            let mut reports = tx.prepare(REPORTS)?;
            assert_eq!(latest.query_row(("n-a", "w"), |r| r.get::<_, String>(1))?, "first");
            let frames = reports.query_map(("n-a", "w", 0), |r| r.get::<_, String>(2))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(frames, ["first", "second"]);
            Ok([latest.get_status(VmStep), reports.get_status(VmStep)])
        };
        let short = work()?;
        tx.execute_batch(
            "WITH RECURSIVE tail(n) AS (VALUES(3) UNION ALL SELECT n+1 FROM tail WHERE n<50000)
             INSERT INTO service_frames SELECT 'n-a',n+50000,'w',n,0,NULL FROM tail;
             INSERT INTO service_frames SELECT 'n-a',seq,'old',seq,0,iif(seq%2,'config_options','error') FROM service_frames;
             INSERT INTO transcript_events SELECT session,epoch,seq,'text' FROM service_frames WHERE seq>2;",
        )?;
        let long = work()?;
        assert_eq!(short, long);
        Ok(())
    })
}

impl Joined {
    pub(crate) fn observed_options(
        &self,
        tx: &Transaction<'_>,
        session: &str,
        provider: &str,
        version: &str,
    ) -> Result<Value> {
        let mut options = super::summary::latest(tx, session, "config_options")?
            .unwrap_or_default()["options"]
            .take();
        if provider == "grok"
            && let Some(items) = options.as_array_mut()
        {
            items.retain(|o| o["id"] != "mode");
            for item in items {
                if item["id"] == "permission_mode" {
                    item["id"] = json!("mode");
                }
            }
        }
        self.describe_choices(tx, session, &mut options)?;
        let mut preferences = desired(tx, session, false, "service_options")?;
        preferences.extend(desired(tx, session, false, "service_modes")?);
        Ok(
            json!({"session_id":session,"provider":provider,"version":version,"options":options,"preferences":preferences}),
        )
    }
}

#[test]
fn image_fixed_mode_needs_the_matching_signed_launch() -> Result<()> {
    use machine_wire::execution::LaunchBinding;
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        let child = "n-child";
        let raw = json!({"schema":1,"phase":"managed_child","session_id":child,"parent_session_id":"n-parent","machine_id":"fixture","workspace_id":"demo","cwd":"/managed/n-child/workspace","profile":"image_v1"});
        let image = serde_json::from_value(raw)?;
        let pin = calls::images::Pin { binding: image, generation: "digest".into(), account: "one".into() };
        let mut view = View::new(machine_link::Session {
            account: "one".into(), epoch: 1, worker: Some("worker".into()),
            launch: machine_wire::StartSession {
                provider: "codex".into(), provider_generation_digest:"digest".into(),
                session_id:child.into(),provider_version:"version".into(),generation:"worker-build".into(),
                cwd:pin.binding.cwd.clone(), ..Default::default()
            },
        }).unwrap();
        tx.execute("INSERT INTO service_modes(session,name,desired,revision) VALUES(?,'mode',?,1)",(child,json!("read-only").to_string()))?;
        assert!(pending(tx,&view)?.is_some());
        view.binding.launch.execution_binding = Some(Box::new(LaunchBinding::Image(pin.binding.clone())));
        tx.execute("INSERT INTO service_sessions VALUES(?,?),(?,?)",("n-parent",b"{}".as_slice(),child,b"{}".as_slice()))?;
        tx.execute("INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms) VALUES('c','n-parent','op','d','task','one',?,'c','text',0)",[child])?;
        tx.execute("INSERT INTO agent_image_rounds(call,binding) VALUES('c',?)",[serde_json::to_vec(&pin)?])?;
        assert!(pending(tx,&view)?.is_none());
        tx.execute("INSERT INTO service_options(session,name,desired,revision) VALUES(?,'model',?,1)",(child,json!("model-a").to_string()))?;
        assert!(pending(tx,&view)?.is_some());
        view.binding.account = "other".into();
        assert!(matches!(pending(tx,&view)?, Some(OptionWait::ImageMismatch)));
        view.binding.account = "one".into();
        tx.execute("UPDATE service_modes SET desired=?",[json!("agent-full-access").to_string()])?;
        assert!(matches!(pending(tx,&view)?, Some(OptionWait::ImageMismatch)));
        Ok(())
    })
}

#[test]
fn a_model_that_the_worker_lost_holds_the_prompt_with_a_reason() -> Result<()> {
    let root = tempfile::tempdir()?;
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        let report = |models: &[&str], efforts: &[&str]| -> Result<()> {
            let list = |v: &[&str]| v.iter().map(|v| json!({"value":v})).collect::<Vec<_>>();
            let event = json!({"options":[
                {"id":"model","currentValue":models[0],"options":list(models)},
                {"id":"thought_level","currentValue":"low","options":list(efforts)}]});
            tx.execute(
                "INSERT OR REPLACE INTO transcript_events VALUES('n-a','w',1,?)",
                [json!({"frame":{"event":event}}).to_string()],
            )?;
            Ok(())
        };
        tx.execute_batch(
            "INSERT INTO transcript_heads VALUES('n-a','w',1,1,1,0);
             INSERT INTO service_frames VALUES('n-a',1,'w',1,0,'config_options');",
        )?;
        let mut map = Map::new();
        models::complete(&mut map, None);
        create(tx, "n-a", &map)?;
        let view = |provider: &str| {
            let mut view = View::new(machine_link::Session {
                account: "one".into(),
                epoch: 1,
                worker: Some("w".into()),
                launch: machine_wire::StartSession {
                    provider: provider.into(),
                    provider_generation_digest: "digest".into(),
                    provider_version: "version".into(),
                    generation: "worker-build".into(),
                    cwd: "/".into(),
                    session_id: "n-a".into(),
                    ..Default::default()
                },
            })
            .unwrap();
            view.position = 1;
            view
        };
        let state = |provider: &str| -> Result<(String, bool, bool)> {
            match pending(tx, &view(provider))? {
                Some(OptionWait::Change(c)) => Ok((c.name, c.missing, c.send)),
                _ => bail!("no wait"),
            }
        };
        report(&["gemini-helium", "gemini-4-neon"], &["low", "high"])?;
        assert_eq!(state("antigravity")?, ("model".into(), false, true));
        report(&["gemini-helium"], &["low", "high"])?;
        assert_eq!(state("antigravity")?, ("model".into(), true, false));
        assert_eq!(state("codex")?, ("model".into(), false, true));
        report(&["gemini-4-neon"], &["low"])?;
        assert_eq!(state("antigravity")?, ("thought_level".into(), true, false));
        report(&["gemini-4-neon"], &["low", "high"])?;
        assert_eq!(state("antigravity")?, ("thought_level".into(), false, true));
        Ok(())
    })
}
