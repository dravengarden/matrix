//! A session that begins as a copy of another one: its first worker copies the
//! thread of the source up to one finished turn, on the same account, Machine
//! and project, in its own worktree. Nothing here ever starts a turn.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

const MARK: &str = "(fork)";
const EARLY: &str = "not accepted: wait for the first answer of this session before forking";
const BUSY_SOURCE: &str =
    "not accepted: this session is still working, wait or fork from a finished turn";

pub(super) const OTHER_TREE: &str =
    "not accepted: a worktree can only be copied within its own project and Machine";
pub(super) const NO_TREE: &str =
    "not accepted: Source worktree is not materialized yet; retry once the session is ready";
pub(super) const BUSY_TREE: &str = "not accepted: Source agent or background work is active; set include_uncommitted to false to branch from committed HEAD, or wait until idle";

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_duplicates(session TEXT PRIMARY KEY,intent BLOB NOT NULL) STRICT;
         CREATE TABLE IF NOT EXISTS service_forks(session TEXT PRIMARY KEY,source TEXT NOT NULL,intent BLOB NOT NULL,
         thread TEXT NOT NULL,message TEXT,tree TEXT NOT NULL,before INTEGER NOT NULL) STRICT;",
    )?;
    Ok(())
}

/// The session that this one is a copy of.
pub(super) fn source(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT source FROM service_forks WHERE session=?",
            [session],
            |r| r.get(0),
        )
        .optional()?)
}

/// What to copy, and the state of the source when it was asked for.
#[derive(Clone)]
pub(super) struct Order {
    handoff: Option<Handoff>,
    /// Another session hands the work over. The page moves drafts itself.
    carry: bool,
    pub(super) q: Fork,
    revision: u64,
    cursor: Value,
    /// Work runs on in the source after its turn, as far as this account knows.
    background: bool,
}

/// The end of a finished turn: the ID of its last answer, if the worker named
/// it, the first position of the transcript that the copy does not have, and
/// the turn itself.
pub(super) type Point = (Option<String>, u64, String);

/// The newest finished turn, or the one that this answer ended.
pub(super) fn point(
    tx: &Transaction<'_>,
    session: &str,
    wanted: Option<&str>,
    cut: Option<u64>,
) -> Result<Option<Point>> {
    let mut frames = tx.prepare(
        "SELECT f.position,e.frame FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=? AND f.position>? AND (instr(e.frame,'turn_ended') OR instr(e.frame,'turn_started') OR instr(e.frame,'agent_message_chunk')) ORDER BY f.position DESC",
    )?;
    let mut frames = frames.query((session, renewal::context_start(tx, session)?))?;
    let mut end = None;
    while let Some(row) = frames.next()? {
        let raw: Value = serde_json::from_str(&row.get::<_, String>(1)?).unwrap_or_default();
        let event = &raw["frame"]["event"];
        if event["event"] == "turn_started" {
            end = None;
        } else if event["event"] == "turn_ended" {
            let turn = event["turn_id"].as_str().unwrap_or_default().to_owned();
            end = Some((row.get::<_, u64>(0)? + 1, turn));
        } else if event["event"] == "update"
            && event["update"]["sessionUpdate"] == "agent_message_chunk"
            && let Some((before, turn)) = end.take()
        {
            let message = event["update"]["messageId"].as_str();
            if (wanted.is_none() || wanted == message)
                && cut.is_none_or(|n| row.get::<_, u64>(0).is_ok_and(|position| position + 1 == n))
            {
                return Ok(Some((message.map(str::to_owned), before, turn)));
            }
        }
    }
    Ok(None)
}

fn marked(title: &str) -> String {
    if title.ends_with(MARK) {
        return title.into();
    }
    let title: String = title.chars().take(150).collect();
    format!("{} {MARK}", title.trim_end())
}

fn copy_options(tx: &Transaction<'_>, q: &Fork, table: &str) -> Result<()> {
    tx.execute(&format!("INSERT INTO {table}(session,name,desired,revision) SELECT ?,name,desired,1 FROM {table} WHERE session=? ON CONFLICT(session,name) DO NOTHING"),(&q.session,&q.source))?;
    Ok(())
}

/// A linked copy runs what its source runs. The creation filled in the default
/// of the service where the person chose nothing, and that one gives way.
fn inherit_options(tx: &Transaction<'_>, q: &Fork, t: &ForkTarget) -> Result<()> {
    if t.model.is_none() {
        tx.execute(
            "DELETE FROM service_options WHERE session=?1 AND (name='model' OR (name='thought_level' AND ?3))
             AND EXISTS(SELECT 1 FROM service_options WHERE session=?2 AND name='model')",
            (&q.session, &q.source, t.effort.is_none()),
        )?;
    }
    copy_options(tx, q, "service_options")
}

impl Joined {
    fn intent(caller: &Principal, q: &Fork) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&("fork", caller, q))?)
    }

    /// The same request answers with the session it made, however often it comes.
    pub(super) async fn fork(&self, caller: Principal, q: &Fork) -> Result<Response> {
        self.copy_to(
            caller,
            q,
            None,
            crate::http::action(&Request::Fork(q.clone())),
            None,
        )
        .await
    }

    pub(super) async fn copy_to(
        &self,
        caller: Principal,
        q: &Fork,
        handoff: Option<Handoff>,
        browser: Option<crate::http::Browser>,
        control: Option<control::Order>,
    ) -> Result<Response> {
        self.check_person(&caller, &q.source)?;
        ensure!(self.offers.fork, "not accepted: forking is not available");
        let prior: Option<Vec<u8>> = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT intent FROM service_forks WHERE session=?1 UNION ALL SELECT intent FROM service_duplicates WHERE session=?1",
                    [&q.session],
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        let source = self.registration(&q.source)?;
        if let Some(prior) = prior {
            ensure!(handoff.is_none(), "operation conflict");
            ensure!(prior == Self::intent(&caller, q)?, "operation conflict");
            let reg = self.registration(&q.session)?;
            return Ok(Response::Accepted(Accepted {
                tag: AcceptedTag::Accepted,
                stopping: None,
                session: q.session.clone(),
                operation: q.operation.clone(),
                start: Some(self.summary(&q.session, &reg)?.start),
            }));
        }
        ensure!(
            self.find_registration(&q.session)?.is_none(),
            "session already exists"
        );
        self.db.read_with(|tx| shelved::open(tx, &q.source))?;
        // As on the original duplicate-options path, refuse a managed
        // child before preparing either a linked copy or a native fork.
        let managed: bool = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE child=?)",
                [&q.source],
                |r| r.get(0),
            )?)
        })?;
        ensure!(!managed, "not accepted: A managed call cannot be forked");
        let target = q.target.as_ref();
        ensure!(
            target.is_none() || self.offers.fork_target,
            "not accepted: fork targets unavailable"
        );
        let linked = target.is_some_and(|t| t.linked == Some(true));
        let mut provider = source.provider.clone();
        let mut project = source.project().map(str::to_owned);
        if let Some(t) = target {
            ensure!(
                source.owner == caller && source.project().is_some(),
                "not accepted: source unavailable"
            );
            ensure!(
                t.account.is_some() == t.provider.is_some()
                    && t.account.as_ref().is_none_or(|a| a == &self.scope),
                "not accepted: different account"
            );
            if linked {
                ensure!(
                    q.message.is_none() && t.account.is_some(),
                    "not accepted: linked copy needs a full source and account"
                );
                provider = t.provider.clone().context("missing provider")?;
                project = t.project.clone().or(project);
            } else {
                ensure!(
                    t.provider.as_ref().is_none_or(|v| v == &provider)
                        && t.project
                            .as_ref()
                            .is_none_or(|v| Some(v) == project.as_ref())
                        && t.agent.is_none()
                        && t.before.is_none()
                        && t.tree.is_none()
                        && t.inherit != Some(false),
                    "not accepted: native fork requires the same agent and project"
                );
            }
        }
        let create = Request::Create(Create {
            title: None,
            sources: handoff
                .as_ref()
                .and_then(|h| h.sources.clone())
                .or_else(|| linked.then(|| vec![q.source.clone()])),
            agent: target.and_then(|t| t.agent.clone()),
            tag: CreateTag::Create,
            operation: q.operation.clone(),
            session: q.session.clone(),
            provider,
            project,
            first: handoff.as_ref().and_then(|h| h.text.clone()),
            model: target.and_then(|t| t.model.clone()),
            effort: target.and_then(|t| t.effort.clone()),
            mode: None,
        });
        ensure!(create.validate().is_ok(), "invalid creation");
        if q.message.is_some() && self.answers_a_command(q)? {
            bail!("not accepted: a fork cannot start at the answer to a command")
        }
        let (revision, mut state) = self.latest(&q.source)?;
        let order = Order {
            carry: control.is_some(),
            handoff,
            q: q.clone(),
            revision,
            cursor: state["cursor"].take(),
            background: self.background_work(&q.source)?,
        };
        let by = control.as_ref().map_or(caller, control::Order::by);
        // Only the copy explicitly requested by this browser inherits its grant.
        let answer = crate::http::BROWSER
            .scope(
                browser.map(|b| (b, create.clone())),
                self.accept_all(by, &create, None, None, Some(order), control),
            )
            .await?;
        // The list of folders can have the new session as well.
        self.changed("");
        Ok(answer)
    }

    /// The worker may answer a command itself, and its copy would not find that answer.
    fn answers_a_command(&self, q: &Fork) -> Result<bool> {
        let id: Option<String> = self.db.read_with(|tx| {
            let Some((.., turn)) = point(tx, &q.source, q.message.as_deref(), None)? else {
                return Ok(None);
            };
            Ok(tx
                .query_row(
                    "SELECT id FROM service_ops WHERE session=? AND attempt=?",
                    (&q.source, turn),
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        let Some(id) = id else { return Ok(false) };
        let message = self.message(&q.source, &id)?;
        let text = message["first"]["text"]
            .as_str()
            .or_else(|| message["prompt"]["text"].as_str())
            .unwrap_or_default();
        let text = self.effective_text(&q.source, &id, text)?;
        Ok(text.trim_start().starts_with('/'))
    }

    /// In the write that creates the session. Any refusal leaves nothing behind.
    pub(super) fn store_fork(
        &self,
        tx: &Transaction<'_>,
        order: &Order,
        reg: &Registration,
        caller: &Principal,
    ) -> Result<()> {
        let Order {
            handoff,
            carry,
            q,
            revision,
            cursor,
            background,
        } = order;
        let s = &q.source;
        let source = Self::registration_in(tx, s)?.context("unknown session")?;
        if let Some(t) = &q.target
            && t.linked == Some(true)
        {
            ensure!(
                source.owner == *caller
                    && !manage::resting(tx, s)?
                    && reg.account() == t.account.as_deref()
                    && Some(&reg.provider) == t.provider.as_ref(),
                "not accepted: linked source or target unavailable"
            );
            Self::check_revision(tx, s, *revision)?;
            if let Some(before) = t.before {
                ensure!(
                    handoff.is_none() && before > 1 && point(tx, s, None, Some(before))?.is_some(),
                    "not accepted: select a finished answer"
                );
                ensure!(tx.execute("UPDATE service_links SET cutoff=?1 WHERE session=?2 AND source=?3 AND carrier IS NULL AND cutoff>=?1",(before-1,&q.session,s))?==1,"source changed");
            }
            if let Some(h) = handoff {
                self.check_rest(tx, s, cursor)?;
                ensure!(cursor["queue"] == json!([]), "queued prompts");
                handoff::commit(tx, h, &q.session, (self.now)())?;
                if let Some(mark) = &h.draft {
                    drafts::take(tx, s, mark)?;
                }
                if *carry {
                    self.carry_drafts(tx, s, (&q.session, reg))?;
                }
            }
            if let Some(tree) = &t.tree {
                self.copies_tree(tx, s, &q.session, tree, (cursor, *background))?;
            }
            tx.execute(
                "INSERT INTO service_duplicates VALUES(?,?)",
                (&q.session, Self::intent(caller, q)?),
            )?;
            if t.inherit != Some(false)
                && source.provider == reg.provider
                && profiles::allows_override(tx, &q.session)?
            {
                inherit_options(tx, q, t)?;
            }
            return Ok(());
        }
        ensure!(
            self.provider_kinds.get(&source.digest) == Some(&ProviderKind::Codex)
                && self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Codex),
            "not accepted: only Codex sessions can be forked"
        );
        ensure!(
            source.scope == reg.scope && source.project().is_some() && self.execution.is_none(),
            "not accepted: only a session with its own worktree can be forked"
        );
        shelved::open(tx, s)?;
        let special: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE child=?1) OR EXISTS(SELECT 1 FROM service_colocated WHERE session=?1)",
            [s],
            |r| r.get(0),
        )?;
        ensure!(!special, "not accepted: A managed call cannot be forked");
        let project::Checkout::Ready(_) = Self::checkout_in(tx, s)? else {
            bail!("not accepted: wait until the worktree of this session is ready")
        };
        let view = machine::view(tx, s)?;
        let thread = view.as_ref().and_then(|v| v.thread_id()).context(EARLY)?;
        if let Some(reason) = view
            .as_ref()
            .and_then(|v| self.login_reason(&source, &v.binding))
        {
            bail!("not accepted: {reason}");
        }
        if q.message.is_none() {
            Self::check_revision(tx, s, *revision)?;
            let active: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_cursor WHERE session=? AND active IS NOT NULL)",
                [s],
                |r| r.get(0),
            )?;
            ensure!(
                !active
                    && view.as_ref().is_none_or(|v| v.turn.is_none())
                    && !matches!(
                        cursor["phase"].as_str(),
                        Some("running" | "writing" | "uncertain")
                    )
                    && cursor["queue"].as_array().is_none_or(Vec::is_empty),
                BUSY_SOURCE
            );
        }
        let found = point(tx, s, q.message.as_deref(), None)?;
        let (message, before, _) = found.context(if q.message.is_some() {
            "not accepted: this answer did not end a finished turn"
        } else {
            EARLY
        })?;
        let tree: String = tx.query_row(
            "SELECT name FROM service_worktrees WHERE session=?",
            [s],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO service_forks VALUES(?,?,?,?,?,?,?)",
            (
                &q.session,
                s,
                Self::intent(caller, q)?,
                thread,
                message,
                tree,
                before,
            ),
        )?;
        profiles::inherit(tx, s, &q.session)?;
        for table in ["service_options", "service_modes"] {
            copy_options(tx, q, table)?;
        }
        let title: Option<String> = tx
            .query_row(
                "SELECT title FROM service_activity WHERE session=? AND title<>''",
                [s],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO service_activity(session,created,changed,title) VALUES(?,?,?,?)
 ON CONFLICT(session) DO UPDATE SET title=excluded.title",
            (
                &q.session,
                (self.now)(),
                (self.now)(),
                marked(title.as_deref().unwrap_or(s)),
            ),
        )?;
        folders::beside(tx, s, &q.session)
    }

    /// The copy can begin with the worktree of its source, as that is now.
    pub(super) fn copies_tree(
        &self,
        tx: &Transaction<'_>,
        source: &str,
        copy: &str,
        tree: &CopiedTree,
        (cursor, background): (&Value, bool),
    ) -> Result<()> {
        ensure!(
            self.execution.is_none() && calls::same_repository(tx, source, copy).is_ok(),
            OTHER_TREE
        );
        ensure!(calls::managed::ready_tree(tx, source)?.is_some(), NO_TREE);
        ensure!(
            *tree == CopiedTree::Committed
                || (!background
                    && cursor["queue"].as_array().is_none_or(Vec::is_empty)
                    && self.check_rest(tx, source, cursor).is_ok()),
            BUSY_TREE
        );
        Ok(())
    }

    /// What the first worker copies. Later workers continue the copy itself.
    /// The whole thread needs no message, unless its source went on meanwhile.
    pub(super) fn native_fork(&self, session: &str) -> Result<Option<machine_wire::NativeFork>> {
        self.db.read_with(|tx| {
            // A clear removes the thread ID, but must never rearm the initial copy.
            if clearing::position(tx, session)? > 0 {
                return Ok(None);
            }
            Ok(tx
                .query_row(
                    "SELECT thread,CASE WHEN json_extract(CAST(intent AS TEXT),'$[2].message') IS NOT NULL OR EXISTS(
 SELECT 1 FROM service_frames f JOIN transcript_events e USING(session,epoch,seq)
 WHERE f.session=source AND f.position>=before AND instr(e.frame,'turn_started')) THEN message END
 FROM service_forks WHERE service_forks.session=?",
                    [session],
                    |r| {
                        Ok(machine_wire::NativeFork {
                            agent_session_id: r.get(0)?,
                            message_id: r.get(1)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    /// The worktree that the one of this session begins with, and `false` if
    /// only what is committed there.
    pub(crate) fn fork_tree(&self, session: &str) -> Result<Option<(String, Option<bool>)>> {
        self.db.read_with(|tx| {
            // A tree that is gone is refused by its name, never another one.
            let copied: Option<(String, String)> = tx
                .query_row(
                    "SELECT d.tree,coalesce(w.name,d.source) FROM (
                     SELECT json_extract(CAST(intent AS TEXT),'$[2].target.tree') AS tree,
                            json_extract(CAST(intent AS TEXT),'$[2].source') AS source
                     FROM service_duplicates WHERE session=?) d
                     LEFT JOIN service_worktrees w ON w.session=d.source WHERE d.tree IS NOT NULL",
                    [session],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((tree, name)) = copied {
                return Ok(Some((name, (tree == "committed").then_some(false))));
            }
            let fork = tx
                .query_row(
                    "SELECT tree FROM service_forks WHERE session=?",
                    [session],
                    |r| r.get(0),
                )
                .optional()?;
            match fork {
                Some(tree) => Ok(Some((tree, None))),
                None => Ok(calls::managed::copied_tree(tx, session)?.map(|tree| (tree, None))),
            }
        })
    }
}

pub(super) fn describe(tx: &Transaction<'_>, row: &mut Summary) -> Result<()> {
    // Keep the original receipt for retries without displaying the cleared history.
    if clearing::position(tx, &row.session)? > 0 {
        row.forked = None;
        return Ok(());
    }
    row.forked = tx
        .kept_row(
            "SELECT source,before FROM service_forks WHERE session=?",
            [&row.session],
            |r| {
                Ok(Forked {
                    session: r.get(0)?,
                    before: r.get(1)?,
                })
            },
        )
        .optional()?;
    Ok(())
}

#[test]
fn a_copy_is_marked_once() {
    assert_eq!(marked("Work"), "Work (fork)");
    assert_eq!(marked("Work (fork)"), "Work (fork)");
    assert!(marked(&"x".repeat(160)).chars().count() <= 160);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_linked_copy_keeps_the_model_of_its_source_unless_one_was_chosen() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        options::install(&tx)?;
        let all = [("model", "helium"), ("thought_level", "low")];
        for (name, source, asked, expected) in [
            ("whole", &all[..], json!({}), ["helium", "low"]),
            (
                "model",
                &all,
                json!({"model":"opus","effort":"high"}),
                ["opus", "high"],
            ),
            ("effort", &all, json!({"effort":"high"}), ["helium", "high"]),
            // The source reports no effort, so the copy asks for none.
            ("plain", &all[..1], json!({}), ["helium", ""]),
            ("old", &[], json!({}), ["gemini-4-neon", "high"]),
        ] {
            for (key, value) in source {
                tx.execute(
                    "INSERT INTO service_options(session,name,desired,revision) VALUES(?,?,?,1)",
                    (format!("n-s-{name}"), key, json!(value).to_string()),
                )?;
            }
            let copy = format!("n-{name}");
            let q: Fork = serde_json::from_value(
                json!({"tag":"fork","operation":name,"session":copy,"source":format!("n-s-{name}"),"target":asked}),
            )?;
            let t = q.target.as_ref().context("target")?;
            let mut map = serde_json::Map::new();
            for (key, value) in [("model", &t.model), ("thought_level", &t.effort)] {
                if let Some(value) = value {
                    map.insert(key.into(), json!(value));
                }
            }
            models::complete(&mut map, None);
            options::create(&tx, &copy, &map)?;
            inherit_options(&tx, &q, t)?;
            let get = |key: &str| -> Result<String> {
                let text: Option<String> = tx
                    .query_row(
                        "SELECT desired FROM service_options WHERE session=? AND name=?",
                        (&copy, key),
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(text.map_or(Ok(String::new()), |t| serde_json::from_str(&t))?)
            };
            assert_eq!([get("model")?, get("thought_level")?], expected, "{name}");
        }
        Ok(())
    }
}
