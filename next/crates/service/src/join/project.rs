//! A session owns its Machine checkout for its entire lifetime. The
//! registration and source pin are committed together, before preparation.
use super::*;
use rusqlite::{OptionalExtension, Transaction};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Project {
    pub name: String,
    pub machine: String,
    pub source_path: String,
}

pub(crate) enum Checkout {
    Legacy,
    Prepare(String),
    Ready(String),
    Failed(String),
}

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_projects(
        session TEXT PRIMARY KEY REFERENCES service_sessions(session),
        machine TEXT NOT NULL, root TEXT NOT NULL, cwd TEXT, failure TEXT,
        UNIQUE(machine,cwd), CHECK(cwd IS NULL OR failure IS NULL)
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
    pub(crate) fn with_projects(mut self, projects: &[Project], machine: &str) -> Self {
        if !projects.is_empty() {
            self.projects = Some(Arc::new(
                projects
                    .iter()
                    .filter(|p| p.machine == machine)
                    .map(|p| (p.name.clone(), p.clone()))
                    .collect(),
            ));
        }
        self
    }

    pub(super) fn create_scope(&self, c: &Create) -> Result<Option<String>> {
        match (&self.projects, &c.project) {
            (None, None) => Ok((self.scope != self.original).then(|| self.scope.clone())),
            (Some(projects), Some(name)) if projects.contains_key(name) => {
                ensure!(
                    self.execution.is_none(),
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
        }
        Ok(())
    }
    pub(crate) fn checkout(&self, s: &str) -> Result<Checkout> {
        self.db.read_with(|tx| Self::checkout_in(tx, s))
    }
    pub(super) fn checkout_in(tx: &Transaction<'_>, s: &str) -> Result<Checkout> {
        // A link binding may precede Create. Claim always requires a registration
        // and checks the committed project again before the first byte.
        if !Self::registration_in(tx, s)?.is_some_and(|reg| reg.project().is_some()) {
            return Ok(Checkout::Legacy);
        }
        tx.query_row(
            "SELECT root,cwd,failure FROM service_projects WHERE session=?",
            [s],
            |r| {
                Ok(if let Some(reason) = r.get(2)? {
                    Checkout::Failed(reason)
                } else if let Some(cwd) = r.get(1)? {
                    Checkout::Ready(cwd)
                } else {
                    Checkout::Prepare(r.get(0)?)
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
            Checkout::Prepare(_) if starting => {
                Some("Preparing the session Git worktree on the Machine.".into())
            }
            _ => None,
        })
    }
}

pub(crate) fn finish(
    db: &Journal,
    s: &str,
    machine: &str,
    root: &str,
    result: Result<String, String>,
) -> Result<()> {
    db.write_with(|tx| {
        let (cwd, error) = match result {
            Ok(path) => (Some(path), None),
            Err(reason) => (
                None,
                Some(
                    format!("Worktree preparation failed. {}", reason.trim())
                        .chars()
                        .take(512)
                        .collect::<String>(),
                ),
            ),
        };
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
            Ok(tx.query_row(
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
