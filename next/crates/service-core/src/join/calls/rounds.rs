//! What a managed child reads, as in the old system. For a Codex child its
//! Machine makes a private copy for every call: the commits, staged, changed
//! and new files of the caller. It never writes the tree of the caller.
//! Every query here finds its rows by the key of one call or one child.
use super::*;
use crate::host::mcp::sessions::recorded::{self, Recorded};
use machine_wire::execution::{
    ImageChild, ImageProfile, ImageRound, PreparedImage, RoundPreflight,
};

/// What a call names besides its instruction.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub files: Vec<String>,
    pub root: Option<String>,
    pub task: Option<String>,
    pub base: Option<String>,
    pub fresh: bool,
    /// The recorded history that the child reads instead of a worktree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<recorded::Scope>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Input {
    /// The folder on the Machine of the caller.
    pub source: String,
    pub context: Context,
}

/// How far the newest call of a child is.
#[derive(Debug, PartialEq)]
pub(in crate::join) enum Stage {
    /// The Machine must make the copy for this call.
    Wanted(String),
    /// Another call with the same input answers for this one.
    Reused(String),
    Ready(String),
    Failed(String),
}

const ENDED: &str = "The files of this call were removed. Start a new call.";
/// As in the old system, counted from the end of the newest call of a child.
const KEPT_MS: u64 = 3 * 24 * 3_600_000;
/// Removals that one look begins.
const TOGETHER: u32 = 32;
/// How many attempts one review input may have had.
const MOST_ATTEMPTS: usize = 128;
/// The longest answer that is read as a whole, as in the old system.
const MOST_TEXT: u64 = 900 * 1024;
const COMPLETE: &str = "complete";

/// Whether the Machine copies for this child afresh.
pub(in crate::join) fn reads(tx: &Transaction<'_>, child: &str) -> Result<bool> {
    Ok(tx
        .prepare(
            "SELECT 1 FROM agent_calls JOIN agent_read_rounds USING(call)
             WHERE child=? AND worktree=0",
        )?
        .exists([child])?)
}

pub(in crate::join) fn stage(tx: &Transaction<'_>, child: &str) -> Result<Option<Stage>> {
    if tx
        .prepare("SELECT 1 FROM agent_read_ends WHERE child=?")?
        .exists([child])?
    {
        return Ok(Some(Stage::Failed(ENDED.into())));
    }
    let newest = tx
        .query_row(
            "SELECT c.call,c.state='open' AND c.cancel_operation IS NULL,r.refusal,r.reused,
                    EXISTS(SELECT 1 FROM agent_image_rounds WHERE call=c.call)
             FROM agent_calls c JOIN agent_read_rounds r USING(call)
             WHERE c.child=? AND r.worktree=0 ORDER BY c.rowid DESC LIMIT 1",
            [child],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((call, open, refusal, reused, ready)) = newest else {
        return Ok(None);
    };
    Ok(Some(match (open, reused, &refusal) {
        (true, Some(from), _) => Stage::Reused(from),
        (true, None, None) if !ready => Stage::Wanted(call),
        // Without a copy for the newest call the child keeps its earlier one.
        _ => match images::pin(tx, child)? {
            Some(pin) if ready || !open => Stage::Ready(pin.binding.cwd),
            _ => Stage::Failed(refusal.unwrap_or_else(|| ENDED.into())),
        },
    }))
}

/// In the write that accepts the call.
pub(super) fn save(
    tx: &Transaction<'_>,
    input: &Input,
    worktree: bool,
    (caller, child): (&str, &str),
    call: &str,
    create: bool,
) -> Result<()> {
    if create && !worktree {
        // The Machine can make a folder whose answer is lost.
        image_cleanup::place(tx, caller, child)?;
    } else if !create {
        ensure!(
            !matches!(stage(tx, child)?, None | Some(Stage::Failed(_))),
            managed::CLOSED
        );
        // The Machine replaces the files. No worker may still read them.
        ensure!(rested(tx, child)?, managed::BUSY);
    }
    tx.execute(
        "INSERT INTO agent_read_rounds(call,input,worktree) VALUES(?,?,?)",
        (call, serde_json::to_vec(input)?, worktree),
    )?;
    Ok(())
}

fn rested(tx: &Transaction<'_>, child: &str) -> Result<bool> {
    Ok(machine::view(tx, child)?.is_none_or(|v| v.exited)
        && !tx
            .prepare("SELECT 1 FROM service_runs WHERE session=? AND exited=0")?
            .exists([child])?)
}

/// Asks the worker of a child to end, the way a long idle one does. The next
/// prompt resumes its conversation. True once it has ended.
pub(super) fn rest(root: &Joined, child: &str) -> Result<bool> {
    let reg = root.registration(child)?;
    let service = route(root, &reg)?;
    let (ended, asked) = root.db.write_with(|tx| {
        if rested(tx, child)? {
            return Ok((true, false));
        }
        let Some(view) = machine::view(tx, child)?.filter(|v| v.binding.worker.is_some()) else {
            return Ok((false, false));
        };
        if !service.host_idle(&reg) {
            return Ok((false, false));
        }
        tx.execute(
            "INSERT OR REPLACE INTO service_rest VALUES(?,?)",
            (child, view.binding.epoch),
        )?;
        Ok((false, true))
    })?;
    if asked {
        service.wake_dispatch();
    }
    Ok(ended)
}

fn input(tx: &Transaction<'_>, call: &str) -> Result<Input> {
    let raw: Vec<u8> = tx.query_row(
        "SELECT input FROM agent_read_rounds WHERE call=?",
        [call],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_slice(&raw)?)
}

/// How to correct a call that the Machine refused before any agent ran. Fixed
/// text, so it never repeats the paths of the caller.
pub fn input_hint(detail: &str) -> Option<&'static str> {
    Some(match detail {
        "context_unsupported" => {
            "every files entry must be a regular file inside root, not a directory or a symlink; list a directory's files one by one"
        }
        "context_unreadable" => {
            "a files entry does not exist under root on the target machine; pass existing paths relative to root"
        }
        "source_unavailable" => {
            "root must be an existing Git worktree inside a workspace this session may read"
        }
        "subdirectory_unsupported" => {
            "root must be the top of a Git worktree (git rev-parse --show-toplevel), not a subdirectory"
        }
        "not_a_repository" => "root must be a Git worktree",
        "unborn_head" => "root needs at least one commit",
        "base_not_found" => {
            "resolve base with git rev-parse in this worktree and pass the full SHA"
        }
        "nothing_to_review" => "commit or save the change, or pass base as the commit before it",
        "submodule_unsupported" => {
            "a submodule has local changes or an unsupported path; clean submodules are retained only as commit pointers, so review submodule contents from that submodule's own Git root"
        }
        "symlink_unsupported" => {
            "the worktree contains a symlink pointing outside root, which a snapshot cannot carry"
        }
        _ => return None,
    })
}

/// What a Machine can check at once, before a new call is accepted. It only
/// saves a wrong attempt: the copy itself is checked again.
pub fn preflight(
    root: &Joined,
    parent: &str,
    op: &str,
    start: &managed::Start,
) -> Result<Option<RoundPreflight>> {
    let context = &start.context;
    if !context.sessions.is_empty()
        || (context.root.is_none() && context.base.is_none() && context.files.is_empty())
        || receipt(root, parent, op)?.is_some()
    {
        return Ok(None);
    }
    let cwd: Option<String> = root.db.read_with(|tx| {
        Ok(tx
            .query_row(
                "SELECT cwd FROM service_projects WHERE session=?",
                [parent],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    })?;
    Ok(cwd.map(|cwd| RoundPreflight {
        cwd,
        root: context.root.clone(),
        base: context.base.clone(),
        files: context.files.clone(),
        review: start.purpose != "analysis",
    }))
}

/// The categories of the old system, with the code of the Machine behind.
fn category(code: &str) -> &'static Unstarted {
    match code {
        "input_changed" => &INPUT_CHANGED,
        "submodule_unsupported"
        | "symlink_unsupported"
        | "filter_unsupported"
        | "subdirectory_unsupported"
        | "context_unsupported"
        | "index_unsupported"
        | "unborn_head" => &UNSUPPORTED_INPUT,
        "context_unreadable" => &CONTEXT_UNREADABLE,
        recorded::UNAVAILABLE => &NO_HISTORY,
        _ => &NO_SNAPSHOT,
    }
}

/// Why the Machine made no copy for the newest call of this child.
pub(in crate::join) fn refusal(
    tx: &Transaction<'_>,
    call: &str,
) -> Result<Option<(&'static Unstarted, String)>> {
    let code: Option<String> = tx
        .query_row(
            "SELECT refusal FROM agent_read_rounds WHERE call=?",
            [call],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(code.map(|code| (category(&code), code)))
}

/// What the call read, in its summary.
pub(super) fn describe(root: &Joined, row: &Row, value: &mut Value) -> Result<()> {
    let revision: Option<String> = root.db.read_with(|tx| {
        Ok(tx
            .query_row(
                "SELECT revision FROM agent_read_rounds WHERE call=?",
                [&row.id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    })?;
    if let Some(revision) = revision {
        value["input_revision"] = json!(revision);
    }
    if let Some(code) = root.fault(row)? {
        value["state"] = json!("failed");
        value["error"] = json!({"code":code});
    }
    if let Some(source) = root.reused_row(row)? {
        if value["state"] == "failed" {
            let code = match (source.state.as_str(), root.fault(&source)?.as_deref()) {
                ("stopped", _) => "review_source_cancelled",
                (_, Some("review_output_truncated")) => "review_source_truncated",
                _ => REUSED.code,
            };
            value["error"] = json!({"code":code,"detail":source.id});
        }
        value["reused_from"] = json!(source.id);
        value["reused_child_session_id"] = json!(source.child);
    }
    Ok(())
}

/// What a reader needs to trust a result: the input of a bound review, its
/// parsed answer and the call it was taken from.
pub(super) fn annotate(
    root: &Joined,
    row: &Row,
    source: Option<&Row>,
    result: &mut Value,
) -> Result<()> {
    let input = root.db.read_with(|tx| {
        tx.prepare("SELECT 1 FROM agent_read_rounds WHERE call=?")?
            .exists([&row.id])?
            .then(|| input(tx, &row.id))
            .transpose()
    })?;
    let Some(Input { context, .. }) = input else {
        return Ok(());
    };
    if let Some(base) = context.base {
        result["review_input"] = json!({"root":context.root,"base":base,"task":context.task});
        let said = source.unwrap_or(row);
        if let Some(attempt) = said.attempt(root)?
            && let Some(answer) = root.whole_answer(&said.child, &attempt, MOST_TEXT)?
            && answer.next == 0
        {
            result["structured"] = serde_json::from_str(answer.text.trim()).unwrap_or_default();
        }
    }
    if !context.sessions.is_empty()
        && let Some(attempt) = row.attempt(root)?
        && let Some(answer) = root.whole_answer(&row.child, &attempt, MOST_TEXT)?
        && let Some(owner) = caller_owner(root, &row.id)?
    {
        result["citations"] = Recorded::new(root, &owner).verify(&context.sessions, &answer.text);
    }
    if let Some(source) = source {
        let (started, ended) = source.times(root)?;
        result["reused_from"] = json!({"call_id":source.id,"child_session_id":source.child,
            "started_at_ms":started,"finished_at_ms":ended});
    }
    Ok(())
}

/// The person whose sessions the caller of this call may read.
fn caller_owner(root: &Joined, call: &str) -> Result<Option<String>> {
    let caller: String = root.db.read_with(|tx| {
        Ok(
            tx.query_row("SELECT caller FROM agent_calls WHERE call=?", [call], |r| {
                r.get(0)
            })?,
        )
    })?;
    Ok(match root.registration(&caller)?.owner {
        Principal::Person(owner) => Some(owner),
        _ => None,
    })
}

/// Whether the call takes the complete result of an earlier one.
pub(in crate::join) fn reused_whole(tx: &Transaction<'_>, call: &str) -> Result<bool> {
    Ok(tx
        .prepare(
            "SELECT 1 FROM agent_read_rounds r JOIN agent_read_rounds o ON o.call=r.reused
             JOIN agent_calls c ON c.call=r.reused
             WHERE r.call=? AND c.state='finished' AND o.outcome=?",
        )?
        .exists([call, COMPLETE])?)
}

impl Joined {
    /// The request for the Machine. A repeated one gets the same receipt.
    /// `None` once the call has failed for what it names.
    pub(crate) fn read_round(&self, child: &str, call: &str) -> Result<Option<ImageRound>> {
        let (input, caller, root) = self.db.read_with(|tx| {
            let (caller, root) = tx.query_row(
                "SELECT c.caller,p.root FROM agent_calls c JOIN service_projects p ON p.session=c.child
                 WHERE c.call=? AND c.child=?",
                (call, child),
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?;
            Ok((input(tx, call)?, caller, root))
        })?;
        let sessions = &input.context.sessions;
        let documents = match caller_owner(self, call)? {
            _ if sessions.is_empty() => vec![],
            Some(owner) => match Recorded::new(self, &owner).documents(sessions) {
                Ok(documents) => documents,
                Err(code) => {
                    self.round_refused(child, call, code)?;
                    return Ok(None);
                }
            },
            None => bail!("person required"),
        };
        Ok(Some(ImageRound {
            parent_session_id: caller,
            child_session_id: child.into(),
            call_id: call.into(),
            workspace_id: self.workspace_id(&root)?,
            source_cwd: input.source,
            profile: ImageProfile::ReadOnlyV1,
            files: input.context.files,
            output_schema: input
                .context
                .base
                .is_some()
                .then(crate::host::mcp::calls::input::output_schema),
            documents,
        }))
    }

    pub(super) fn workspace_id(&self, root: &str) -> Result<String> {
        let roots = self.roots.read().unwrap();
        let mut ids = roots
            .iter()
            .flat_map(|r| &r.workspaces)
            .filter(|w| w.canonical_path == root);
        match (ids.next(), ids.next()) {
            (Some(one), None) => Ok(one.id.clone()),
            _ => bail!("ambiguous workspace"),
        }
    }

    /// The Machine refused, and this call ends with its reason.
    pub(crate) fn round_refused(&self, child: &str, call: &str, code: &str) -> Result<()> {
        ensure!(crate::id("code", code).is_ok(), "invalid code");
        self.db.write_with(|tx| {
            if tx.execute(
                "UPDATE agent_read_rounds SET refusal=? WHERE call=? AND revision IS NULL AND refusal IS NULL",
                (code, call),
            )? == 1
                && images::pin(tx, child)?.is_none()
            {
                // Nothing can ever begin here, and the Machine may have begun its folder.
                tx.execute("INSERT OR IGNORE INTO agent_read_ends VALUES(?,0)", [child])?;
            }
            Ok(())
        })
    }

    /// The Machine made the copy. Its exact place is the only one in which
    /// the worker of this child may start.
    pub(crate) fn round_ready(
        &self,
        machine: &str,
        round: &ImageRound,
        prepared: &PreparedImage,
    ) -> Result<()> {
        let (child, call) = (&round.child_session_id, &round.call_id);
        let binding = ImageChild {
            schema: 1,
            phase: "managed_child".into(),
            session_id: child.clone(),
            parent_session_id: round.parent_session_id.clone(),
            machine_id: machine.into(),
            workspace_id: round.workspace_id.clone(),
            cwd: prepared.cwd.clone(),
            profile: ImageProfile::ReadOnlyV1,
        };
        ensure!(
            prepared
                .cwd
                .ends_with(&format!("/managed/{child}/workspace"))
                && binding.accepts(child, machine, &prepared.cwd),
            "wrong managed place"
        );
        let pin = images::Pin {
            binding,
            generation: String::new(),
            account: self.scope.clone(),
        };
        // An earlier review of the same input answers. Which one is found
        // outside the write, and the unique identity decides a race.
        let mut identity = self.identity(round, prepared)?;
        for _ in 0..MOST_ATTEMPTS {
            let owner = match &identity {
                Some(key) => self.owner(key)?,
                None => None,
            };
            let reused = match owner {
                Some(owner) if owner.id != *call => {
                    if self.answers_for(&owner, call)? {
                        Some(owner.id)
                    } else {
                        let key = identity.take().unwrap_or_default();
                        identity = Some(digest(json!({"input":key,"after":owner.id}))?);
                        continue;
                    }
                }
                _ => None,
            };
            if self.db.write_with(|tx| {
                // The child may have been deleted, or the call answered twice.
                let wanted = matches!(stage(tx, child)?, Some(Stage::Wanted(id)) if id == *call);
                if !wanted {
                    return Ok(true);
                }
                if let Some(first) = images::pin(tx, child)? {
                    ensure!(first == pin, "managed place changed");
                }
                let own = identity.as_ref().filter(|_| reused.is_none());
                if let Some(key) = own
                    && tx
                        .prepare("SELECT 1 FROM agent_read_rounds WHERE identity=?")?
                        .exists([key])?
                {
                    return Ok(false);
                }
                tx.execute(
                    "UPDATE agent_read_rounds SET revision=?,identity=?,reused=? WHERE call=?",
                    (&prepared.input_revision, own, &reused, call),
                )?;
                tx.execute(
                    "INSERT INTO agent_image_rounds(call,binding) VALUES(?,?)",
                    (call, serde_json::to_vec(&pin)?),
                )?;
                Ok(true)
            })? {
                return Ok(());
            }
        }
        bail!("review retry history limit")
    }

    /// Everything that decides the answer of a fresh bound review. The model,
    /// the account and its sign-in count too. Titles and reasons do not.
    fn identity(&self, round: &ImageRound, prepared: &PreparedImage) -> Result<Option<String>> {
        let reg = self.registration(&round.child_session_id)?;
        self.db.read_with(|tx| {
            let input = input(tx, &round.call_id)?;
            let (text, purpose): (String, String) = tx.query_row(
                "SELECT text_digest,input_digest FROM agent_calls WHERE call=?",
                [&round.call_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            // A conversation is one more input that changes.
            let first = reg.creation == round.call_id;
            if input.context.base.is_none() || input.context.fresh || !first {
                return Ok(None);
            }
            let preset: Option<String> = tx
                .query_row(
                    "SELECT preset FROM agent_call_models WHERE session=?",
                    [&round.child_session_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            Ok(Some(digest(json!({
                "schema":1,"task":input.context.task,"base":input.context.base,
                "parent":round.parent_session_id,"workspace":round.workspace_id,
                "source":round.source_cwd,"files":round.files,
                "input_revision":prepared.input_revision,
                "purpose":purpose.split(':').nth(1),"text":text,
                "provider":reg.provider,"generation":reg.digest,"preset":preset,
                "account":self.scope,
                "sign_in":Fence::read(tx, &self.account_scope())?.signed_in(),
            }))?))
        })
    }

    fn owner(&self, identity: &str) -> Result<Option<Row>> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT rowid,caller,call,input_digest,child,prompt,purpose,state,account
                     FROM agent_calls JOIN agent_read_rounds USING(call) WHERE identity=?",
                    [identity],
                    Row::read,
                )
                .optional()?)
        })
    }

    /// A new attempt after an unsuccessful one runs. One that already waited
    /// for that attempt gets its actual failure.
    fn answers_for(&self, owner: &Row, call: &str) -> Result<bool> {
        if owner.state == "open" || (owner.state == "finished" && self.fault(owner)?.is_none()) {
            return Ok(true);
        }
        let (_, ended) = owner.times(self)?;
        let created: u64 = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT created_ms FROM agent_calls WHERE call=?",
                [call],
                |r| r.get(0),
            )?)
        })?;
        Ok(ended.is_none_or(|ended| created <= ended))
    }

    /// Why a finished bound review is none, with the codes of the old system.
    /// Its answer is read once, and the finding stays with the call.
    pub(super) fn fault(&self, row: &Row) -> Result<Option<String>> {
        if row.state != "finished" {
            return Ok(None);
        }
        let known = self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT outcome,input FROM agent_read_rounds WHERE call=?",
                    [&row.id],
                    |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Vec<u8>>(1)?)),
                )
                .optional()?)
        })?;
        let Some((known, raw)) = known else {
            return Ok(None);
        };
        let input: Input = serde_json::from_slice(&raw)?;
        if input.context.base.is_none() {
            return Ok(None);
        }
        let outcome = match known {
            Some(outcome) => outcome,
            None => {
                let Some(outcome) = self.judge(row)? else {
                    return Ok(None);
                };
                self.db.write_with(|tx| {
                    tx.execute(
                        "UPDATE agent_read_rounds SET outcome=? WHERE call=?",
                        (outcome, &row.id),
                    )?;
                    Ok(())
                })?;
                outcome.into()
            }
        };
        Ok((outcome != COMPLETE).then_some(outcome))
    }

    fn judge(&self, row: &Row) -> Result<Option<&'static str>> {
        let source = self.reused_row(row)?;
        let row = source.as_ref().unwrap_or(row);
        let Some(attempt) = row.attempt(self)? else {
            return Ok(Some("review_source_not_reusable"));
        };
        let Some(answer) = self.whole_answer(&row.child, &attempt, MOST_TEXT)? else {
            return Ok(Some("structured_output_invalid"));
        };
        if answer.next != 0 {
            return Ok(Some("review_output_truncated"));
        }
        let Ok(value) = serde_json::from_str::<Value>(answer.text.trim()) else {
            return Ok(Some("structured_output_invalid"));
        };
        let whole = value["review_complete"] == true
            && matches!(
                value["verdict"].as_str(),
                Some("approve" | "needs-attention")
            );
        Ok(Some(if whole { COMPLETE } else { "review_incomplete" }))
    }

    /// The call whose answer this one has.
    pub(super) fn reused_row(&self, row: &Row) -> Result<Option<Row>> {
        self.db.read_with(|tx| {
            Ok(tx
                .query_row(
                    "SELECT c.rowid,caller,c.call,input_digest,child,prompt,purpose,state,account
                     FROM agent_read_rounds r JOIN agent_calls c ON c.call=r.reused WHERE r.call=?",
                    [&row.id],
                    Row::read,
                )
                .optional()?)
        })
    }

    /// True while the call from which this one takes its result still runs.
    /// Its judgement is stored before the prompt of this one is taken back.
    pub(in crate::join) fn source_open(&self, from: &str) -> Result<bool> {
        let row = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT rowid,caller,call,input_digest,child,prompt,purpose,state,account
                 FROM agent_calls WHERE call=?",
                [from],
                Row::read,
            )?)
        })?;
        self.fault(&row)?;
        Ok(row.state == "open")
    }

    /// The children whose newest call ended three days ago. From then on they
    /// read nothing, and the Machine removes their files. A copied worktree
    /// counts as well, and its Machine keeps one with work of its own. The
    /// calls and their results stay. Looks at the children that still have
    /// files, by index, and begins at most 32.
    pub(crate) fn end_old_rounds(&self, now: u64) -> Result<bool> {
        let before = now.saturating_sub(KEPT_MS);
        let old = self.db.read_with(|tx| {
            let placed = tx.table_exists(None, "service_image_cleanup")?;
            let trees = tx.table_exists(None, "service_checkout_cleanup")?;
            let mut found = Vec::new();
            for (there, table, column) in [
                (placed, "service_image_cleanup", "child"),
                (trees, "service_checkout_cleanup", "session"),
            ] {
                if !there {
                    continue;
                }
                let mut query = tx.prepare(&format!(
                    "SELECT t.{column} FROM {table} t WHERE t.{column} GLOB 'n-c-*'
                     AND EXISTS(SELECT 1 FROM agent_calls WHERE child=t.{column}
                        AND instr(input_digest,':')>0 AND input_digest NOT GLOB '*:image_*:*')
                     AND NOT EXISTS(SELECT 1 FROM agent_calls WHERE child=t.{column}
                        AND (state='open' OR ended_ms>?1))
                     AND NOT EXISTS(SELECT 1 FROM service_runs WHERE session=t.{column} AND exited=0)
                     AND NOT EXISTS(SELECT 1 FROM agent_read_ends WHERE child=t.{column})
                     LIMIT ?2"
                ))?;
                for child in query.query_map((before, TOGETHER), |r| r.get::<_, String>(0))? {
                    found.push(child?);
                }
            }
            Ok(found)
        })?;
        for child in &old {
            self.db.write_with(|tx| {
                if rested(tx, child)? {
                    tx.execute("INSERT OR IGNORE INTO agent_read_ends VALUES(?,0)", [child])?;
                }
                Ok(())
            })?;
        }
        Ok(!old.is_empty())
    }
}
