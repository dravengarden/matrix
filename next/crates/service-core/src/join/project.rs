//! A session owns its Machine checkout for its entire lifetime. The
//! registration and source pin are committed together, before preparation.
use super::*;
pub(crate) mod colocated;
use rusqlite::{OptionalExtension, Transaction};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Project {
    pub name: String,
    pub machine: String,
    pub source_path: String,
}

pub(crate) enum Checkout {
    /// The worker runs on another Machine. The execution line prepares the
    /// worktree there and nothing is ever prepared beside the worker.
    Remote(Option<String>),
    Legacy,
    Prepare(String, String, String),
    Ready(String),
    Failed(String),
    /// The Machine must copy the files of the caller for this call.
    Round(String),
    /// This call gets its result from that one, so no worker starts.
    Reused(String),
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_projects(
        session TEXT PRIMARY KEY REFERENCES service_sessions(session),
        machine TEXT NOT NULL, root TEXT NOT NULL, cwd TEXT, failure TEXT,
        UNIQUE(machine,cwd), CHECK(cwd IS NULL OR failure IS NULL)
    ) STRICT;
    CREATE TABLE IF NOT EXISTS service_worktrees(
        session TEXT PRIMARY KEY REFERENCES service_projects(session),
        name TEXT UNIQUE NOT NULL, candidate TEXT, ticket TEXT NOT NULL
    ) STRICT;
    CREATE TABLE IF NOT EXISTS service_colocated(session TEXT PRIMARY KEY REFERENCES service_projects(session),binding BLOB NOT NULL) STRICT;
    CREATE TABLE IF NOT EXISTS service_tree_names(name TEXT PRIMARY KEY) STRICT;
    INSERT OR IGNORE INTO service_worktrees
        SELECT session,session,NULL,'worktree-'||lower(hex(randomblob(16))) FROM service_projects p WHERE NOT EXISTS(SELECT 1 FROM service_worktrees w WHERE w.session=p.session);",
    )?;
    Ok(())
}

pub(crate) fn install_cleanup(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_checkout_cleanup(
        session TEXT PRIMARY KEY, machine TEXT, project TEXT, checkout TEXT, proof TEXT, owner TEXT
    ) STRICT;",
    )?;
    Ok(())
}

impl Registration {
    // The previous binary understands foreign scopes but not projects. An
    // encoded placement must never fall back to its fixed working directory.
    fn project_scope(&self) -> Option<(&str, &str)> {
        self.scope
            .as_deref()?
            .strip_prefix("project/")?
            .split_once('/')
    }
    pub(super) fn account(&self) -> Option<&str> {
        self.project_scope().map(|x| x.0).or(self.scope.as_deref())
    }
    pub(super) fn project(&self) -> Option<&str> {
        self.project_scope().map(|x| x.1)
    }
}

impl Joined {
    pub(super) fn has_project(&self, name: &str) -> bool {
        self.projects.as_ref().is_some_and(|p| p.contains_key(name))
    }

    /// The projects with files on this Machine. An account of a worker Machine
    /// without files serves those of the Machines where its commands run.
    pub(crate) fn with_projects(mut self, projects: &[Project], machine: &str) -> Self {
        if !projects.is_empty() {
            let remote = self.execution.clone();
            self.projects = Some(Arc::new(
                projects
                    .iter()
                    .filter(|p| match &remote {
                        Some(n) => n.serves(machine, &p.machine, &p.source_path),
                        None => p.machine == machine,
                    })
                    .map(|p| (p.name.clone(), p.clone()))
                    .collect(),
            ));
        }
        self
    }

    /// The source of a relay account lies on the code Machine. Its name is a
    /// choice like any project, but no checkout is made beside the worker.
    fn remote_source(&self, c: &Create) -> bool {
        self.execution
            .as_ref()
            .and_then(|network| network.workspace())
            .is_some_and(|name| c.project.as_deref() == Some(name))
    }

    /// The project with a checkout on the worker Machine.
    pub(super) fn local_project<'a>(&self, c: &'a Create) -> Option<&'a str> {
        c.project.as_deref().filter(|_| !self.remote_source(c))
    }

    pub(super) fn create_scope(&self, c: &Create) -> Result<Option<String>> {
        if self.remote_source(c) {
            return Ok((self.scope != self.original).then(|| self.scope.clone()));
        }
        match (&self.projects, &c.project) {
            (None, None) => Ok((self.scope != self.original).then(|| self.scope.clone())),
            (Some(projects), Some(name)) if projects.contains_key(name) => {
                ensure!(
                    self.execution.as_ref().is_none_or(|n| !n.dedicated()),
                    "not accepted: project requires a local workspace on the worker Machine"
                );
                ensure!(
                    c.session
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
                    "invalid session"
                );
                Ok(Some(format!("project/{}/{name}", self.scope)))
            }
            (Some(_), None) => bail!("not accepted: choose a project"),
            _ => bail!("not accepted: project unavailable on this Machine"),
        }
    }
    pub(super) fn pin_project(
        &self,
        tx: &Transaction<'_>,
        s: &str,
        reg: &Registration,
    ) -> Result<()> {
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_tree_names WHERE name=?)",
                [s],
                |r| r.get::<_, bool>(0)
            )?,
            "not accepted: session name unavailable"
        );
        if let Some(name) = reg.project() {
            let p = self
                .projects
                .as_ref()
                .and_then(|ps| ps.get(name))
                .context("unknown project")?;
            tx.execute(
                "INSERT INTO service_projects(session,machine,root) VALUES(?,?,?)",
                (s, &p.machine, &p.source_path),
            )?;
            if let Some(network) = &self.execution {
                let head = self.head.as_deref().context("no worker Machine")?;
                network.choose(tx, s, head, &p.machine, &p.source_path)?;
            }
            tx.execute("INSERT INTO service_worktrees VALUES(?1,?1,NULL,'worktree-'||lower(hex(randomblob(16))))",[s])?;
        }
        Ok(())
    }
    pub(crate) fn checkout(&self, s: &str) -> Result<Checkout> {
        self.db.read_with(|tx| Self::checkout_in(tx, s))
    }
    pub(super) fn checkout_in(tx: &Transaction<'_>, s: &str) -> Result<Checkout> {
        use super::calls::rounds::{self, Stage};
        if let Some(stage) = rounds::stage(tx, s)? {
            return Ok(match stage {
                Stage::Wanted(call) => Checkout::Round(call),
                Stage::Reused(from) => Checkout::Reused(from),
                Stage::Ready(cwd) => Checkout::Ready(cwd),
                Stage::Failed(why) => Checkout::Failed(why),
            });
        }
        if let Some(pin) = super::calls::images::pin(tx, s)? {
            return Ok(Checkout::Ready(pin.binding.cwd));
        }
        // A link binding may precede Create. Claim always requires a registration
        // and checks the committed project again before the first byte.
        if !Self::registration_in(tx, s)?.is_some_and(|reg| reg.project().is_some()) {
            return Ok(Checkout::Legacy);
        }
        if crate::execution::reserved_in(tx, s)? {
            return Ok(Checkout::Remote(tx.query_row(
                "SELECT cwd FROM service_projects WHERE session=?",
                [s],
                |r| r.get(0),
            )?));
        }
        tx.kept_row(
            "SELECT root,cwd,failure,name,ticket FROM service_projects JOIN service_worktrees USING(session) WHERE session=?",
            [s],
            |r| {
                Ok(if let Some(reason) = r.get(2)? {
                    Checkout::Failed(reason)
                } else if let Some(cwd) = r.get(1)? {
                    Checkout::Ready(cwd)
                } else {
                    Checkout::Prepare(r.get(0)?,r.get(3)?,r.get(4)?)
                })
            },
        )
        .optional()?
        .context("missing project binding")
    }
    pub(super) fn project_reason(
        &self,
        s: &str,
        reg: &Registration,
        starting: bool,
    ) -> Result<Option<String>> {
        if reg.project().is_none() {
            return Ok(None);
        }
        Ok(match self.checkout(s)? {
            Checkout::Failed(reason) => Some(reason),
            Checkout::Round(_) if starting => {
                Some("Copying the files of the calling session on the Machine.".into())
            }
            Checkout::Prepare(..) | Checkout::Remote(None) if starting => {
                Some("Preparing the session Git worktree on the Machine.".into())
            }
            _ => None,
        })
    }
}

/// Before the reason of the Machine, for the person who can retry.
pub(super) const FAILED: &str =
    "Worktree preparation failed. Fix the cause and retry with the issue ID. ";

pub(crate) fn finish(
    db: &Journal,
    s: &str,
    machine: &str,
    root: &str,
    name: &str,
    proof: Option<&str>,
    result: Result<(String, bool), String>,
) -> Result<()> {
    db.write_with(|tx| {
        // A deletion can commit while Git is working. Its reserved name
        // cannot be used again. Ignore the late answer, including cleanup
        // authority, without failing the journal or the other sessions.
        if super::purge::deleted(tx, s)? {
            return Ok(());
        }
        if let Ok((cwd,true))=&result && name==s && let Some(proof)=proof.filter(|v| !v.is_empty() && v.len()<=8192) {
            tx.execute("INSERT INTO service_checkout_cleanup VALUES(?,?,?,?,?,NULL)",(s,machine,root,cwd,proof))?;
        }
        let mut candidate=None;
        let (cwd, error) = match result {
            Ok((path,true)) => (Some(path), None),
            Ok((path,false))=>{
                let reason=format!("The worktree existed already and may be incomplete. Check it, then choose use or fresh with the issue ID. {path}");
                candidate=Some(path);
                (None,Some(reason.chars().take(512).collect()))
            },
            Err(reason) => (
                None,
                Some(
                    format!("{FAILED}{}", reason.trim())
                        .chars()
                        .take(512)
                        .collect::<String>(),
                ),
            ),
        };
        ensure!(tx.execute("UPDATE service_worktrees SET candidate=?, ticket='worktree-'||lower(hex(randomblob(16))) WHERE session=? AND name=?",
            (candidate,s,name))?==1,"stale workspace name");
        ensure!(
            tx.execute(
                "UPDATE service_projects SET cwd=?,failure=?
            WHERE session=? AND machine=? AND root=? AND cwd IS NULL AND failure IS NULL",
                (cwd, error, s, machine, root)
            )? == 1,
            "stale worktree response"
        );
        Ok(())
    })
}

// Hello always carries the list, including when it is empty. Partial
// inventories without workspaces leave the last advertisement intact.
pub(super) struct Roots {
    pub(super) workspaces: Vec<machine_wire::MachineWorkspace>,
    paths: std::collections::BTreeSet<String>,
    legacy: Option<String>,
    account: Option<String>,
}

fn outside(path: &str) -> String {
    format!("{}{path}", machine_link::UNTRUSTED_WORKSPACE)
        .chars()
        .take(512)
        .collect()
}

impl Joined {
    pub(crate) fn advertise(&self, cwd: &str, roots: &[machine_wire::MachineWorkspace]) {
        if self.execution.is_some() {
            return;
        }
        let paths: std::collections::BTreeSet<_> = roots
            .iter()
            .map(|r| r.canonical_path.as_str())
            .filter(|p| *p == "/" || project_path(p))
            .map(str::to_owned)
            .collect();
        let legacy = (!std::path::Path::new(cwd)
            .ancestors()
            .any(|p| p.to_str().is_some_and(|p| paths.contains(p)))
            || std::path::Path::new(cwd)
                .components()
                .any(|c| c == std::path::Component::ParentDir))
        .then(|| outside(cwd));
        // Project placements use the exact source root for preparation.
        // The Machine manages its own separate worktree directory.
        let account = match &self.projects {
            Some(projects) if !projects.is_empty() => projects
                .values()
                .all(|p| !paths.contains(&p.source_path))
                .then(|| outside(&projects.first_key_value().unwrap().1.source_path)),
            _ => legacy.clone(),
        };
        *self.roots.write().unwrap() = Some(Roots {
            workspaces: roots.to_vec(),
            paths,
            legacy,
            account,
        });
        self.wake_dispatch();
    }

    pub(crate) fn workspace_hold(&self) -> Option<String> {
        self.roots.read().unwrap().as_ref()?.account.clone()
    }

    pub(super) fn workspace_reason(&self, s: &str, reg: &Registration) -> Result<Option<String>> {
        if reg.project().is_none() {
            return Ok(self
                .roots
                .read()
                .unwrap()
                .as_ref()
                .and_then(|r| r.legacy.clone()));
        }
        let root: String = self.db.read_with(|tx| {
            Ok(tx.kept_row(
                "SELECT root FROM service_projects WHERE session=?",
                [s],
                |r| r.get(0),
            )?)
        })?;
        Ok(self
            .roots
            .read()
            .unwrap()
            .as_ref()
            .filter(|r| !r.paths.contains(&root))
            .map(|_| outside(&root)))
    }
}
pub(crate) fn project_path(path: &str) -> bool {
    path.len() <= 4096
        && !path.contains(char::is_control)
        && path
            .strip_prefix('/')
            .is_some_and(|p| p.split('/').all(|part| !matches!(part, "" | "." | "..")))
}

impl Joined {
    pub(super) fn project_issue(&self, s: &str) -> Result<Option<InputIssue>> {
        self.db.read_with(|tx| {
            Ok(tx.kept_row(
            "SELECT ticket,failure FROM service_projects JOIN service_worktrees USING(session)
             WHERE session=? AND failure IS NOT NULL",[s],|r|Ok(InputIssue{
                 input_id:r.get(0)?,state:IssueState::Held,reason:r.get(1)?
             })).optional()?)
        })
    }

    // Bind a person's decision and receipt to this one preparation result.
    pub(super) fn choose_tree(
        tx: &Transaction<'_>,
        s: &str,
        choice: &str,
        ticket: &str,
    ) -> Result<()> {
        let candidate: Option<String> = tx
            .query_row(
                "SELECT candidate FROM service_projects JOIN service_worktrees USING(session)
             WHERE session=? AND ticket=? AND failure IS NOT NULL AND cwd IS NULL",
                (s, ticket),
                |r| r.get(0),
            )
            .optional()?
            .context("stale worktree decision")?;
        let cwd = match (choice, candidate) {
            ("use", Some(path)) => Some(path),
            ("fresh", Some(_)) => {
                // Reserve the name even if a later choice abandons this checkout.
                // No user-selected session may inherit its directory.
                let name: String =
                    tx.query_row("SELECT 'n-tree-'||lower(hex(randomblob(16)))", [], |r| {
                        r.get(0)
                    })?;
                ensure!(
                    tx.execute(
                        "INSERT INTO service_tree_names SELECT ?1 WHERE NOT EXISTS
                    (SELECT 1 FROM service_sessions WHERE session=?1)",
                        [&name]
                    )? == 1,
                    "worktree name taken"
                );
                tx.execute(
                    "UPDATE service_worktrees SET name=?,candidate=NULL WHERE session=?",
                    (&name, s),
                )?;
                None
            }
            // Colocated workers must use the session name. Once the
            // person has moved the old directory aside, retry that name
            // without ever accepting the unverified existing directory.
            ("retry", Some(_))
                if Self::registration_in(tx, s)?
                    .is_some_and(|reg| reg.provider == "antigravity") =>
            {
                tx.execute(
                    "UPDATE service_worktrees SET candidate=NULL WHERE session=?",
                    [s],
                )?;
                None
            }
            ("retry", None) => None,
            _ => bail!("not accepted: that checkout choice is unavailable"),
        };
        ensure!(tx.execute("UPDATE service_projects SET cwd=?, failure=NULL WHERE session=? AND cwd IS NULL AND failure IS NOT NULL",(cwd,s))?==1,"worktree changed");
        Ok(())
    }
}

#[test]
fn an_account_beside_the_files_comes_before_one_that_is_away() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("ledger"), &dir.path().join("witness"))?;
    Joined::install_events(&db)?;
    let projects = ["one", "two"].map(|machine| Project {
        name: format!("on-{machine}"),
        machine: machine.into(),
        source_path: format!("/{machine}"),
    });
    let targets = projects.iter().map(|p| crate::execution::Target {
        service: "service".into(),
        worker: "head".into(),
        code: p.machine.clone(),
        workspace: "root".into(),
        source_path: p.source_path.clone(),
        executor_digest: format!("sha256:{}", "a".repeat(64)),
        worker_service: None,
    });
    let network = Arc::new(crate::execution::Network::heads(
        db.clone(),
        targets.collect(),
        "near".into(),
    )?);
    let account = |scope: &str| Joined::new(db.clone(), Arc::default(), scope.into());
    let near = |gate: fn() -> StartGate| {
        account("near")
            .with_projects(&projects, "one")
            .with_admission(move |_| gate())
    };
    let far = |gate: fn() -> StartGate| -> Result<Joined> {
        Ok(account("far")
            .with_head(&network, "head")?
            .with_projects(&projects, "head")
            .with_admission(move |_| gate()))
    };
    let away = far(|| StartGate::Open)?;
    // Each account has the projects it can work in, the head those of its hands.
    let open = near(|| StartGate::Open);
    assert!(open.has_project("on-one") && !open.has_project("on-two"));
    assert!(away.has_project("on-one") && away.has_project("on-two"));
    let first = |all: Vec<&Joined>| {
        let found = Joined::nearest(all);
        assert_eq!(found.len(), 1);
        found[0].scope.clone()
    };
    assert_eq!(first(vec![&away, &open]), "near");
    assert_eq!(first(vec![&away]), "far");
    let signed_out = near(|| StartGate::LoginPending);
    assert_eq!(first(vec![&signed_out, &away]), "far");
    // Nothing is won by going away to an account that is not ready either.
    let held = near(|| StartGate::Held);
    let mut both_held = away.clone();
    both_held.gate = Arc::new(|_| StartGate::Held);
    assert_eq!(first(vec![&held, &both_held]), "near");
    Ok(())
}
