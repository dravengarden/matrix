//! What becomes of a session's question for an extension. It lives in the
//! receipt of that operation, in a field that the session never sees. Only the
//! page confirms, and the confirmation and the claim of the install are one
//! transaction.
use super::*;
use machine_wire::{InstallStep, InstallTarget, PluginKind};
use serde::{Deserialize, Serialize};

/// Questions that wait for a person in the whole service.
const OPEN: usize = 5;
const PER_HOUR: usize = 3;
/// Of all sessions of a person, which an agent can make more of.
const PER_PERSON: usize = 6;
const HOUR_MS: u64 = 60 * 60 * 1000;
/// A person may be asleep. File, digest and target are checked at the click.
pub(crate) const LIFE_MS: u64 = 24 * HOUR_MS;
/// A refusal holds this long for the other sessions of the person, and always
/// for the one that asked.
const REMEMBERED_MS: u64 = 7 * LIFE_MS;
/// More than `OPEN`, because an ended one stays until its session is told.
const SWEPT: u32 = 64;
/// It may hold two addresses.
const MAX_RECEIPT: usize = 12 * 1024;

pub(crate) const VOID: &str = "the question is closed or changed";

/// Created with the setting only. They hold nothing that an older service
/// would have to know.
pub(crate) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS agent_install_open ON agent_operations(created_ms)
          WHERE json_extract(receipt,'$.install.open')=1;
         CREATE INDEX IF NOT EXISTS agent_installs_by_time ON agent_operations(created_ms)
          WHERE json_extract(receipt,'$.install') IS NOT NULL;
         CREATE INDEX IF NOT EXISTS agent_install_artifact
          ON agent_operations(json_extract(receipt,'$.install.card.artifact'))
          WHERE json_extract(receipt,'$.install.card.artifact') IS NOT NULL;
         CREATE INDEX IF NOT EXISTS agent_installs ON agent_operations(caller,created_ms)
          WHERE json_extract(receipt,'$.install') IS NOT NULL;",
    )?;
    Ok(())
}

/// In a copy of a lost service nobody knows what was sent since.
pub(super) fn park(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE agent_operations SET receipt=json_set(json_remove(receipt,'$.install'),'$.status','unknown')
         WHERE json_extract(receipt,'$.install.open')=1",
        [],
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    /// The service gets and checks the file.
    Preparing,
    Waiting,
    /// A person confirmed. It is never sent again.
    Sent,
    /// It ended, and its session does not know yet.
    Untold,
    Told,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Catalog {
        plugin: String,
        version: String,
        digest: String,
    },
    Url(String),
    File(String),
}

/// Who published what is replaced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Before {
    /// Nothing is replaced.
    Nobody,
    Same,
    Other(String),
    Unknown,
}

/// What the person sees. Every part of it is checked again at the click.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Card {
    pub plugin: String,
    pub version: String,
    pub kind: PluginKind,
    pub publisher: String,
    pub key: String,
    /// The service itself names this key in its catalog.
    pub known: bool,
    pub artifact: String,
    /// The digest of the stored file.
    pub bytes: String,
    pub target: InstallTarget,
    pub replaces: Option<String>,
    pub before: Before,
    /// The address that gave the file, if it is not the one that was asked.
    pub from: Option<String>,
    pub sessions: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Install {
    open: bool,
    pub stage: Stage,
    pub machine: String,
    pub source: Source,
    /// Words of the agent, for the person.
    pub reason: String,
    /// The creation of the session, which no later session has.
    creation: String,
    pub card: Option<Card>,
    pub step: Option<InstallStep>,
    /// The artifact that a person refused to this session.
    refused: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub session: String,
    pub operation: String,
    pub created: u64,
    pub install: Install,
}

impl Asked {
    /// Changes with everything that the person decides on.
    pub(crate) fn binding(&self) -> Result<String> {
        let i = &self.install;
        let all = (
            &self.session,
            &self.operation,
            &i.creation,
            &i.machine,
            &i.source,
            &i.reason,
            &i.card,
        );
        use sha2::{Digest, Sha256};
        Ok(format!(
            "sha256:{:x}",
            Sha256::digest(serde_json::to_vec(&all)?)
        ))
    }

    pub(crate) fn expired(&self, now: u64) -> bool {
        now.saturating_sub(self.created) >= LIFE_MS
    }
}

/// How it ended, as the session reads it.
pub(crate) enum End {
    Installed(Value),
    Not(&'static str, String),
    /// A person has to look.
    Unclear,
}

const REFUSED: &str = "refused_by_person";

impl End {
    fn write(&self, receipt: &mut Value) {
        receipt["phase"] = json!("ended");
        match self {
            Self::Installed(result) => {
                receipt["status"] = json!("accepted");
                receipt["http_status"] = json!(200);
                receipt["result"] = result.clone();
            }
            Self::Not(code, message) => {
                receipt["status"] = json!("rejected");
                receipt["error"] = json!(code);
                receipt["message"] = json!(message);
            }
            Self::Unclear => {
                receipt["status"] = json!("unknown");
                receipt["message"] = json!(UNCLEAR);
            }
        }
    }
}

const UNCLEAR: &str = "A person confirmed it and it was sent once, but the Machine has not said what became of it. It is never sent again by itself. Do not ask again.";

/// What the session reads meanwhile.
fn meanwhile(receipt: &mut Value, stage: Stage) {
    let (status, phase, message) = match stage {
        Stage::Preparing => (
            "pending",
            "preparing",
            "the service gets and checks the file",
        ),
        Stage::Waiting => (
            "pending",
            "waiting_for_person",
            "a person decides in the app; end your turn, a message comes when it is decided",
        ),
        Stage::Sent => ("unknown", "installing", UNCLEAR),
        Stage::Untold | Stage::Told => return,
    };
    receipt["status"] = json!(status);
    receipt["phase"] = json!(phase);
    receipt["message"] = json!(message);
}

fn of(receipt: &Value) -> Result<Install> {
    Ok(serde_json::from_value(receipt["install"].clone())?)
}

/// Takes the private part out of a receipt for its session.
pub(super) fn shown(receipt: &mut Value, created: u64, now: u64) -> bool {
    let Some(raw) = receipt.as_object_mut().and_then(|r| r.remove("install")) else {
        return false;
    };
    // Also without the setting, when nobody closes it.
    if matches!(raw["stage"].as_str(), Some("preparing" | "waiting"))
        && now.saturating_sub(created) >= LIFE_MS
    {
        expired().write(receipt);
    }
    true
}

pub(crate) fn expired() -> End {
    End::Not("expired", "nobody decided within 24 hours".into())
}

/// The session as it was when it asked. A sleeping one or one between two
/// turns is the same.
fn same(tx: &Transaction<'_>, asked: &Asked) -> Result<bool> {
    Ok(manage::trashed(tx, &asked.session)?.is_none()
        && Joined::registration_in(tx, &asked.session)?
            .is_some_and(|r| r.owner.signed_in() && r.creation == asked.install.creation))
}

const ROW: &str = "SELECT caller,operation,created_ms,receipt FROM agent_operations";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, u64, String)> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
}

fn asked((session, operation, created, raw): (String, String, u64, String)) -> Result<Asked> {
    Ok(Asked {
        session,
        operation,
        created,
        install: of(&serde_json::from_str(&raw)?)?,
    })
}

/// At most `SWEPT` rows, by the index of the open ones.
fn open(tx: &Transaction<'_>) -> Result<Vec<Asked>> {
    let rows = tx
        .prepare_cached(&format!(
            "{ROW} WHERE json_extract(receipt,'$.install.open')=1 ORDER BY created_ms LIMIT {SWEPT}"
        ))?
        .query_map([], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // One that cannot be read never holds up the others.
    Ok(rows.into_iter().filter_map(|r| asked(r).ok()).collect())
}

fn one(tx: &Transaction<'_>, session: &str, operation: &str) -> Result<(Asked, Value)> {
    let found = tx
        .query_row(
            &format!("{ROW} WHERE caller=? AND operation=?"),
            (session, operation),
            row,
        )
        .optional()?
        .context(VOID)?;
    let receipt = serde_json::from_str(&found.3)?;
    Ok((asked(found)?, receipt))
}

fn store(tx: &Transaction<'_>, asked: &Asked, mut receipt: Value) -> Result<()> {
    receipt["install"] = serde_json::to_value(&asked.install)?;
    let text = receipt.to_string();
    ensure!(text.len() <= MAX_RECEIPT, "receipt too large");
    tx.execute(
        "UPDATE agent_operations SET receipt=? WHERE caller=? AND operation=?",
        (text, &asked.session, &asked.operation),
    )?;
    Ok(())
}

/// Whether the two sessions act for the same person. Of a session that is gone
/// nobody knows it, and then it counts.
fn together(tx: &Transaction<'_>, other: &str, own: &Registration) -> Result<bool> {
    Ok(Joined::registration_in(tx, other)?.is_none_or(|r| r.owner == own.owner))
}

/// Who asked since then, once for each question.
fn askers(tx: &Transaction<'_>, since: u64) -> Result<Vec<String>> {
    Ok(tx
        .prepare_cached(
            "SELECT caller FROM agent_operations WHERE created_ms>?
             AND json_extract(receipt,'$.install') IS NOT NULL",
        )?
        .query_map([since], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The questions that showed a card of exactly this artifact.
fn about(tx: &Transaction<'_>, artifact: &str) -> Result<Vec<(Asked, String)>> {
    let rows = tx
        .prepare_cached(&format!(
            "{ROW} WHERE json_extract(receipt,'$.install.card.artifact')=? ORDER BY created_ms DESC"
        ))?
        .query_map([artifact], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|found| {
            let receipt: Value = serde_json::from_str(&found.3)?;
            let status = receipt["status"].as_str().unwrap_or_default().to_owned();
            Ok((asked(found)?, status))
        })
        .collect()
}

/// How many questions of this session wait for its row in the list.
pub(in crate::join) fn waiting(tx: &Transaction<'_>, session: &str) -> Result<u64> {
    Ok(tx
        .prepare_cached(
            "SELECT count(*) FROM agent_operations WHERE caller=? AND created_ms>=0
             AND json_extract(receipt,'$.install') IS NOT NULL
             AND json_extract(receipt,'$.install.stage')='waiting'",
        )?
        .query_row([session], |r| r.get(0))?)
}

impl Joined {
    pub fn asks_for_extensions(&self) -> bool {
        self.offers.installs
    }

    /// Opens the receipt of a question. `Err` with a code says why not, and
    /// nothing is stored.
    pub(crate) fn ask_install(
        &self,
        mut order: Order,
        machine: &str,
        source: Source,
        reason: String,
    ) -> Result<Result<(), &'static str>> {
        let lane = self.lane(&order.caller)?;
        let now = (self.now)();
        self.db.write_with(|tx| {
            let sender = order.sender(tx, &lane)?;
            if placed(tx, &order.caller)?.is_none_or(|own| !self.offers.reach.contains(&own)) {
                return Ok(Err("machine_scope_denied"));
            }
            // The address is asked before the person, so it must not carry
            // out what the session could not send itself.
            if matches!(source, Source::Url(_)) && !self.acts_freely(tx, &order.caller, &sender)? {
                return Ok(Err("needs_full_access"));
            }
            let all = open(tx)?;
            let undecided = |a: &&Asked| !matches!(a.install.stage, Stage::Untold);
            if all
                .iter()
                .filter(undecided)
                .any(|a| a.session == order.caller)
            {
                return Ok(Err("one_at_a_time"));
            }
            if all.iter().filter(undecided).count() >= OPEN || all.len() >= SWEPT as usize {
                return Ok(Err("capacity"));
            }
            let (mut own, mut all) = (0, 0);
            for caller in askers(tx, now.saturating_sub(HOUR_MS))? {
                own += usize::from(caller == order.caller);
                all += usize::from(together(tx, &caller, &sender)?);
            }
            if own >= PER_HOUR || all >= PER_PERSON {
                return Ok(Err("too_many"));
            }
            meanwhile(&mut order.receipt, Stage::Preparing);
            order.receipt["install"] = serde_json::to_value(Install {
                open: true,
                stage: Stage::Preparing,
                machine: machine.into(),
                source,
                reason,
                creation: sender.creation,
                card: None,
                step: None,
                refused: None,
            })?;
            ensure!(
                order.receipt.to_string().len() <= MAX_RECEIPT,
                "receipt too large"
            );
            order.receipt(tx, now)?;
            Ok(Ok(()))
        })
    }

    pub(crate) fn installs_open(&self) -> Result<Vec<Asked>> {
        self.db.read_with(open)
    }

    pub(crate) fn install_asked(&self, session: &str, operation: &str) -> Result<Asked> {
        self.db.read_with(|tx| Ok(one(tx, session, operation)?.0))
    }

    /// Whether the session that asked still is the one that asked.
    pub(crate) fn install_stands(&self, asked: &Asked) -> Result<bool> {
        self.db.read_with(|tx| same(tx, asked))
    }

    /// The card appears, or the one that waits is drawn again.
    pub(crate) fn show_install(
        &self,
        asked: &Asked,
        card: Card,
    ) -> Result<Result<(), &'static str>> {
        let at = (self.now)();
        let shown = self.db.write_with(|tx| {
            let (mut now, mut receipt) = one(tx, &asked.session, &asked.operation)?;
            let first = now.install.stage == Stage::Preparing;
            ensure!(
                first
                    || now.install.stage == Stage::Waiting && now.binding()? == asked.binding()?,
                VOID
            );
            ensure!(same(tx, &now)?, VOID);
            let own = Self::registration_in(tx, &now.session)?.context(VOID)?;
            let since = at.saturating_sub(REMEMBERED_MS);
            for (old, _) in about(tx, &card.artifact)? {
                if old.install.refused.is_some()
                    && (old.session == now.session
                        || old.created > since && together(tx, &old.session, &own)?)
                {
                    return Ok(Err("refused_before"));
                }
            }
            now.install.card = Some(card);
            now.install.stage = Stage::Waiting;
            meanwhile(&mut receipt, Stage::Waiting);
            store(tx, &now, receipt)?;
            if first && let Some(push) = &self.push {
                push.record(
                    tx,
                    &now.session,
                    &format!("install:{}", now.operation),
                    None,
                    session_push::Kind::Approval,
                    manage::muted(tx, &now.session)?,
                )?;
            }
            Ok(Ok(()))
        })?;
        self.changed(&asked.session);
        Ok(shown)
    }

    /// The only way to `Sent`. `claim` writes the operation of the Machine in
    /// the same transaction and is false if it was ever sent before.
    pub(crate) fn claim_install(
        &self,
        binding: &str,
        asked: &Asked,
        step: InstallStep,
        claim: impl FnOnce(&Transaction<'_>) -> Result<bool>,
    ) -> Result<()> {
        let at = (self.now)();
        self.db.write_with(|tx| {
            let (mut now, mut receipt) = one(tx, &asked.session, &asked.operation)?;
            ensure!(
                now.install.stage == Stage::Waiting
                    && now.binding()? == binding
                    && !now.expired(at)
                    && same(tx, &now)?,
                VOID
            );
            ensure!(claim(tx)?, VOID);
            now.install.stage = Stage::Sent;
            now.install.step = Some(step);
            meanwhile(&mut receipt, Stage::Sent);
            store(tx, &now, receipt)
        })?;
        self.changed(&asked.session);
        Ok(())
    }

    /// A person said no to exactly this card.
    pub(crate) fn refuse_install(&self, asked: &Asked, binding: &str) -> Result<()> {
        self.close_install(asked, Stage::Waiting, Some(binding), &{
            End::Not(
                REFUSED,
                "a person refused it. Do not ask for it again".into(),
            )
        })
    }

    /// Ends it, if it still is where the caller saw it.
    pub(crate) fn end_install(&self, asked: &Asked, end: &End) -> Result<()> {
        self.close_install(asked, asked.install.stage, None, end)
    }

    fn close_install(
        &self,
        asked: &Asked,
        from: Stage,
        binding: Option<&str>,
        end: &End,
    ) -> Result<()> {
        self.db.write_with(|tx| {
            let (mut now, mut receipt) = one(tx, &asked.session, &asked.operation)?;
            ensure!(now.install.stage == from, VOID);
            if let Some(binding) = binding {
                ensure!(now.binding()? == binding, VOID);
            }
            if matches!(end, End::Not(REFUSED, _)) {
                now.install.refused = now.install.card.as_ref().map(|c| c.artifact.clone());
            }
            now.install.stage = Stage::Untold;
            // Nothing of it is needed any more.
            now.install.step = None;
            end.write(&mut receipt);
            store(tx, &now, receipt)
        })?;
        self.changed(&asked.session);
        Ok(())
    }

    /// Tells the session once, as a message from itself. The number of the
    /// message is fixed, so a repeat after a crash is the same message.
    pub(crate) async fn tell_install(&self, asked: &Asked) -> Result<()> {
        let (_, receipt) = self
            .db
            .read_with(|tx| one(tx, &asked.session, &asked.operation))?;
        let gone = !self.install_stands(asked)?
            || (self.now)().saturating_sub(asked.created) >= 3 * LIFE_MS;
        if !gone {
            let what = match receipt["status"].as_str() {
                Some("accepted") => "was installed".to_owned(),
                Some("rejected") => format!(
                    "was not installed ({})",
                    receipt["error"].as_str().unwrap_or_default()
                ),
                _ => "was confirmed, but its result is unclear. Do not ask again".to_owned(),
            };
            // Only names that were checked. Never text of the package.
            let text = format!(
                "[Matrix] The extension of your operation {} {what}. Read it with matrix_receipt, domain control.",
                asked.operation
            );
            // A slash keeps it apart from the operations of the session.
            let id = domain_operation(&asked.session, &format!("{}/installed", asked.operation))?;
            self.send_message(
                &asked.session,
                &id,
                &content::Message::new(&text, &[]).map_err(anyhow::Error::msg)?,
                Way::Queue { front: false },
                Order::helping(asked.session.clone(), &id),
            )
            .await?;
        }
        self.db.write_with(|tx| {
            let (mut now, receipt) = one(tx, &asked.session, &asked.operation)?;
            ensure!(now.install.stage == Stage::Untold, VOID);
            now.install.stage = Stage::Told;
            now.install.open = false;
            store(tx, &now, receipt)
        })
    }

    /// Publisher and key of an artifact that a person had installed this way.
    pub(crate) fn installed_by(&self, artifact: &str) -> Result<Option<(String, String)>> {
        self.db.read_with(|tx| {
            let mut all = about(tx, artifact)?.into_iter();
            let done = all.find(|(_, status)| status == "accepted");
            Ok(done
                .and_then(|(asked, _)| asked.install.card)
                .map(|card| (card.publisher, card.key)))
        })
    }

    /// The title that the person knows the session by.
    pub(crate) fn install_title(&self, session: &str) -> Result<String> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT title FROM service_activity WHERE session=?",
                    [session],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_default())
        })
    }

    /// Where the files of a session lie, if its Machine can show them.
    pub(crate) fn install_place(&self, session: &str) -> Result<Option<(String, String)>> {
        self.db.read_with(|tx| {
            Ok(Self::place_in(tx, session, &self.offers.tree)?.map(|p| (p.machine, p.root)))
        })
    }
}
