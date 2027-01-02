//! Agent API calls use the same account checks, child and receipt transaction
//! as the installed gateway. The wire request cannot supply a parent.
use super::*;

#[derive(Clone, Debug)]
pub struct Start {
    pub image: Option<images::Pin>,
    pub provider: String,
    pub purpose: String,
    pub instruction: String,
    pub child: Option<String>,
    pub title: String,
    pub preset: Option<String>,
    pub risk: Option<String>,
    pub reason: Option<String>,
    pub notify: bool,
}

/// The caller's work cannot be given to the child, so nothing starts.
#[derive(Debug)]
pub struct NoSource(pub &'static str);
impl std::fmt::Display for NoSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for NoSource {}

const NO_TREE: &str =
    "a review needs a caller with its own Git worktree that is ready; nothing was started";
const ELSEWHERE: &str = "no account of this provider on the Machine of your worktree can take the call, so the child could not read your change; nothing was started. Choose another provider";
const STALE: &str = "a review child keeps the copy of your worktree from its start and cannot see later changes; nothing was started. Use a fresh review.start and put the earlier findings in focus";
const KEPT: &str = "\n\nYour worktree is still the copy from the start of this conversation. Later changes of the caller are not in it.";

const MISSING: &str = "\n\nYour worktree is a copy of the caller's. It lacks ignored files, nested Git repositories and the contents of submodules, and Git LFS files are only pointers: do not report these as missing from the change, but name what you could not read.";

/// What the child of a managed call reads. Only this value gives out the
/// instruction, so its words and the worktree belong together.
#[derive(Clone)]
pub(super) enum Reads {
    /// A worktree of its own that begins with the commits and the uncommitted
    /// files of this tree of the caller. The Machine never writes the source.
    Copy(String),
    /// The worktree from the start of the conversation.
    Kept,
    /// The files which the Machine already copied for a picture.
    Picture,
    /// The fixed directory of an account without projects.
    Folder,
}
impl Reads {
    pub(super) fn of(root: &Joined, parent: &str, start: &Start) -> Result<Self> {
        let review = start.purpose != "analysis";
        if start.image.is_some() {
            return Ok(Self::Picture);
        }
        if start.child.is_some() {
            ensure!(!review, NoSource(STALE));
            return Ok(Self::Kept);
        }
        if root.registration(parent)?.project().is_none() {
            ensure!(!review, NoSource(NO_TREE));
            return Ok(Self::Folder);
        }
        let tree = root.db.read_with(|tx| ready_tree(tx, parent))?;
        Ok(Self::Copy(tree.context(NoSource(NO_TREE))?))
    }
    fn instruction(&self, start: &Start) -> String {
        match self {
            Self::Kept => format!("{}{KEPT}", start.instruction),
            Self::Copy(_) if start.purpose != "analysis" => {
                format!("{}{MISSING}", start.instruction)
            }
            _ => start.instruction.clone(),
        }
    }
    /// An account on the caller's Machine must take a call that copies.
    pub(super) fn local(&self, found: bool) -> Result<()> {
        ensure!(found || !matches!(self, Self::Copy(_)), NoSource(ELSEWHERE));
        Ok(())
    }
    /// In the write that accepts the call, after the child has its place.
    pub(super) fn check(&self, tx: &Transaction<'_>, caller: &str, child: &str) -> Result<()> {
        if let Self::Copy(tree) = self {
            same_repository(tx, caller, child).context(NoSource(ELSEWHERE))?;
            ensure!(
                ready_tree(tx, caller)?.as_ref() == Some(tree),
                NoSource(NO_TREE)
            );
        }
        Ok(())
    }
}

/// One row by its key. The name of a ready tree never changes.
pub(in crate::join) fn ready_tree(tx: &Transaction<'_>, session: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT name FROM service_projects JOIN service_worktrees USING(session)
             WHERE session=? AND cwd IS NOT NULL",
            [session],
            |r| r.get(0),
        )
        .optional()?)
}

/// The tree of the caller with which the one of a managed child begins. One
/// row by the index of the child. Without that tree it is an error, never
/// another worktree.
pub(in crate::join) fn copied_tree(tx: &Transaction<'_>, child: &str) -> Result<Option<String>> {
    let caller: Option<String> = tx
        .query_row(
            "SELECT caller FROM agent_calls WHERE child=? AND instr(input_digest,':')>0 LIMIT 1",
            [child],
            |r| r.get(0),
        )
        .optional()?;
    caller
        .map(|caller| ready_tree(tx, &caller)?.context(NoSource(NO_TREE)))
        .transpose()
}

impl Start {
    pub(super) fn request(
        &self,
        root: &Joined,
        parent: &str,
        source: &str,
        reads: &Reads,
    ) -> Result<CallStart> {
        let review = self.purpose != "analysis" && self.image.is_none();
        let provider = if self.provider == "auto" && (!review || !root.review_routing) {
            root.preferred_target(parent)?
                // Claude is a target only by choice. Its sessions ask Codex.
                .unwrap_or_else(|| {
                    if source == "claude-code" {
                        "codex"
                    } else {
                        source
                    }
                    .into()
                })
        } else {
            self.provider.clone()
        };
        ensure!(
            (provider == "auto" || agent_defaults::supported(&provider))
                && !root.person_only_account(&provider),
            "provider refused"
        );
        Ok(CallStart {
            provider,
            account: self.image.as_ref().map(|p| p.account.clone()),
            project: None,
            purpose: if review {
                CallPurpose::Review
            } else {
                CallPurpose::Task
            },
            text: reads.instruction(self),
            title: self.title.clone(),
            preset: self.preset.clone(),
            base: None,
            commit: None,
            risk: self.risk.clone(),
            reason: if review && self.risk.is_some() {
                self.reason.clone()
            } else {
                None
            },
        })
    }
}

pub async fn start(
    root: &Joined,
    parent: &str,
    ask: Start,
    action: &str,
    args: Value,
    op: String,
    limits: Limits,
) -> Result<Value> {
    let digest = format!(
        "{}:{}:{}",
        if ask.notify { "notify" } else { "silent" },
        ask.purpose,
        digest((action, &args))?
    );
    let action = if ask.child.is_some() {
        "calls.continue"
    } else {
        "calls.start"
    };
    invoke_as(
        root,
        (Principal::Agent(parent.into()), parent.into()),
        action,
        args,
        Some(op),
        limits,
        Plan::Managed(Box::new(ask), digest),
    )
    .await
}

impl Row {
    pub(super) fn managed_purpose(&self) -> &str {
        self.digest
            .split(':')
            .nth(1)
            .unwrap_or(if self.purpose == "task" {
                "analysis"
            } else {
                "review"
            })
    }
    pub(super) fn continuation(
        root: &Joined,
        parent: &str,
        start: &Start,
        reads: &Reads,
    ) -> Result<CallContinue> {
        let child = start.child.as_ref().context("missing child")?;
        let row = root.db.read_with(|tx| {
            Ok(tx.query_row(
                &format!("{SELECT}AND child=? ORDER BY rowid DESC LIMIT 1"),
                (parent, child),
                Self::read,
            )?)
        })?;
        // A picture can be drawn first and then edited in the same conversation.
        ensure!(
            (row.managed_purpose() == start.purpose
                || (start.image.is_some() && images::is_image(row.managed_purpose())))
                && row.digest.contains(':'),
            "wrong child purpose"
        );
        let provider = root.registration(child)?.provider;
        ensure!(
            start.provider == "auto" || start.provider == provider,
            "wrong child provider"
        );
        Ok(CallContinue {
            call: row.id,
            text: reads.instruction(start),
        })
    }
    pub(super) fn summary(&self, root: &Joined) -> Result<Value> {
        let view = self.view(root)?;
        let provider = root.registration(&self.child)?.provider;
        let ((op, created, ended, notice, stopping), set, (began, last), machine) =
            root.db.read_with(|tx| {
                let row: (String, u64, Option<u64>, String, bool) = tx.query_row(
                    "SELECT operation,created_ms,ended_ms,notice,cancel_operation IS NOT NULL
                     FROM agent_calls WHERE call=?",
                    [&self.id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?;
                // The first and the last event of the turn of this prompt.
                let turn: (Option<u64>, Option<String>) = tx
                    .query_row(
                        "SELECT (SELECT f.changed FROM service_begin b JOIN service_frames f
                            ON f.session=b.session AND f.epoch=b.worker AND f.seq=b.position
                            WHERE b.attempt=o.attempt),
                         (SELECT t.frame FROM service_end e JOIN transcript_events t
                            ON t.session=e.session AND t.epoch=e.worker AND t.seq=e.position
                            WHERE e.attempt=o.attempt)
                         FROM service_ops o WHERE o.session=? AND o.id=?",
                        (&self.child, command(&self.prompt)),
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .unwrap_or_default();
                let machine: Option<String> = tx
                    .query_row(
                        "SELECT machine FROM service_projects WHERE session=?",
                        [&self.child],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok((row, configuration(tx, &self.child)?, turn, machine))
            })?;
        let usage = last
            .and_then(|frame| serde_json::from_str::<Value>(&frame).ok())
            .map(|frame| frame["frame"]["event"]["usage"].clone());
        let state = match self.state.as_str() {
            "open" if view["approval_waiting"] == true => "waiting_input",
            "open" if view["reason"].is_string() => "queued",
            "open" => "running",
            "finished" => "completed",
            "stopped" => "cancelled",
            "failed" => "failed",
            _ => "waiting_input",
        };
        let mut value = json!({"call_id":self.id,"request_id":op,"child_session_id":self.child,"state":state,"purpose":self.managed_purpose(),
      "provider":provider,"access":"read-only","created_at_ms":created,"started_at_ms":began,
      "updated_at_ms":ended.or(began).unwrap_or(created),"finished_at_ms":ended,
      "provider_account_id":self.account,"runtime_machine_id":machine,
      "preset":route_review::preset_of(&provider,&set),"configuration":set,
      "has_result":self.state=="finished","usage":usage,"cancel_requested":stopping});
        if view["reason"].is_string() {
            value["waiting"] = json!({"reason":view["reason"],"since_ms":created});
        }
        if let Some(code) = view.get("error") {
            value["error"] = json!({"code":code});
            if code == NO_COPY.code
                && let Some(why) = root.db.read_with(|tx| copy_reason(tx, &self.id))?
            {
                value["error"]["detail"] = json!(why);
            }
        }
        if images::is_image(self.managed_purpose()) {
            images::project(root, &self.id, &mut value)?;
        }
        if self.digest.starts_with("notify:") {
            value["notice_delivery"] = json!(notice);
        }
        Ok(value)
    }
}

pub fn summary(root: &Joined, parent: &str, id: &str) -> Result<Value> {
    lookup(root, parent, id)?
        .context("unknown call")?
        .summary(root)
}

pub fn page(root: &Joined, parent: &str, before: Option<&str>, limit: usize) -> Result<Value> {
    let before = before
        .map(|id| lookup(root, parent, id)?.context("unknown call"))
        .transpose()?
        .map_or(i64::MAX, |r| r.position as i64);
    let rows = root.db.read_with(|tx| {
        let mut q = tx.prepare(&format!("{SELECT}AND rowid<? ORDER BY rowid DESC LIMIT ?"))?;
        Ok(q.query_map((parent, before, limit), Row::read)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    let next = rows.get(limit - 1).map(|r| &r.id);
    let calls = rows
        .iter()
        .map(|r| r.summary(root))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"calls":calls,"next_before":next}))
}

pub(super) fn answer(root: &Joined, row: &Row, offset: u64) -> Result<Value> {
    let mut value = row.summary(root)?;
    if images::is_image(row.managed_purpose()) {
        return Ok(value);
    }
    if let Some(id) = row.attempt(root)?
        && let Some(mut a) = root.final_answer(&row.child, &id, offset, reply::PAGE)?
    {
        if a.next != 0 {
            let more = root
                .final_answer(&row.child, &id, a.next, MOST_CHARS - reply::PAGE)?
                .context("answer changed")?;
            ensure!(a.total == more.total, "answer changed");
            a.text.push_str(&more.text);
        }
        value["result"] = json!({"text":a.text});
        value["total"] = json!(a.total);
    }
    Ok(value)
}

/// The options that the worker of this session has or gets next.
pub(in crate::join) fn configuration(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
) -> Result<serde_json::Map<String, Value>> {
    let mut stmt = tx.prepare("SELECT name,desired FROM service_options WHERE session=?")?;
    let rows = stmt.query_map([session], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (name, value) = row?;
        Ok((name, serde_json::from_str(&value)?))
    })
    .collect()
}

#[derive(Debug)]
pub struct TurnLimit {
    pub limit: u64,
    pub used: u64,
}
impl std::fmt::Display for TurnLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("turn limit")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_child_copies_the_tree_of_its_caller_or_nothing() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE TABLE service_projects(session,machine,root,cwd);
      CREATE TABLE service_worktrees(session,name);
      CREATE TABLE agent_calls(caller,child,input_digest);
      INSERT INTO service_projects VALUES('p','one','/source','/trees/p'),('c','one','/source',NULL);
      INSERT INTO service_worktrees VALUES('p','p'),('c','c');
      INSERT INTO agent_calls VALUES('p','c','silent:review:x'),('p','native','x');",
        )?;
        assert_eq!(copied_tree(&tx, "c")?.as_deref(), Some("p"));
        // The older form pins its commits in its text.
        assert_eq!(copied_tree(&tx, "native")?, None);
        let reads = Reads::Copy("p".into());
        reads.check(&tx, "p", "c")?;
        let refused = |reads: &Reads| reads.check(&tx, "p", "c").unwrap_err().is::<NoSource>();
        tx.execute(
            "UPDATE service_projects SET machine='two' WHERE session='c'",
            [],
        )?;
        assert!(refused(&reads));
        tx.execute("UPDATE service_projects SET machine='one',cwd=NULL", [])?;
        assert!(refused(&reads));
        assert!(copied_tree(&tx, "c").is_err());
        Ok(())
    }
    #[test]
    fn only_a_delivered_owner_turn_reopens_the_budget() -> Result<()> {
        let mut db = rusqlite::Connection::open_in_memory()?;
        let tx = db.transaction()?;
        agent_defaults::install(&tx)?;
        tx.execute_batch(
            "CREATE TABLE agent_calls(caller,state);
      CREATE TABLE service_begin(session,attempt);
      CREATE TABLE service_ops(session,attempt,principal,id);",
        )?;
        let ask = || agent_defaults::admit(&tx, "person", "codex", "n-a", "codex", 3);
        for _ in 0..32 {
            ask()?;
        }
        assert!(ask().unwrap_err().is::<ToolLimit>());
        for (attempt, id) in [("a", "command:notice:n"), ("b", "command:owner")] {
            tx.execute(
                "INSERT INTO service_ops VALUES('n-a',?,?,?)",
                (
                    attempt,
                    serde_json::to_vec(&Principal::Person("person".into()))?,
                    id,
                ),
            )?;
            assert!(ask().is_err());
            tx.execute("INSERT INTO service_begin VALUES('n-a',?)", [attempt])?;
            if attempt == "a" {
                assert!(ask().is_err());
            }
        }
        ask()?;
        Ok(())
    }
}
