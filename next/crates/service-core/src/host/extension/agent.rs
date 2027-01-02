//! The way of an agent to the extensions of a Machine: what was changed, and the
//! removal of one through the same `apply` as the page. It installs nothing.
use super::*;
use crate::join::{
    Joined,
    control::{Order, plugins::Right},
};

/// How long one request of an agent is good for.
pub(super) const APPROVED_MS: u64 = 5 * 60 * 1000;
/// How long a plan waits for its confirmation, as in the old Matrix.
pub(super) const PLAN_MS: u64 = 10 * 60 * 1000;
/// A Machine that answers later than this leaves the open receipt as the answer,
/// so that the call holds no place and no release waits for it.
const ANSWER: Duration = Duration::from_secs(25);

pub enum Wish {
    Plan,
    Uninstall(String),
}

/// A code, and what is wrong. Nothing was sent to the Machine.
pub type Refusal = (&'static str, String);

fn no<T>(code: &'static str, why: impl Into<String>) -> std::result::Result<T, Refusal> {
    Err((code, why.into()))
}

fn why(code: Code) -> Refusal {
    match code {
        Code::CONFLICT => (
            "conflict",
            "the session, the Machine, the extension or the plan changed. Nothing was sent. Read plugins.history and ask again".into(),
        ),
        Code::TOO_MANY_REQUESTS => ("capacity", "too many changes of extensions are open".into()),
        Code::NOT_FOUND => ("not_found", "the Machine or the extension is not known here".into()),
        _ => (
            "unavailable",
            "the Machine did not answer. Nothing was sent".into(),
        ),
    }
}

/// The answer after something failed. Only the receipt opens together with the
/// claim, so only its absence proves that nothing was sent.
fn failed(root: &Joined, order: &Order, code: Code) -> std::result::Result<(), Refusal> {
    match root.operation(&order.caller, &order.operation) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(why(code)),
        Err(_) => Err(unclear(())),
    }
}

fn unclear<E>(_: E) -> Refusal {
    (
        "unavailable",
        "it is unclear whether the Machine got it. Read plugins.history before you ask again"
            .into(),
    )
}

impl Machines {
    pub(super) fn manages_extensions(&self, manager: &Arc<Manager>) {
        let _ = self.extensions.set(Arc::downgrade(manager));
    }

    fn manager(&self) -> std::result::Result<Arc<Manager>, Refusal> {
        match self.extensions.get().and_then(std::sync::Weak::upgrade) {
            Some(m) if !m.db.needs_review() => Ok(m),
            _ => no("unavailable", "this service offers no extensions now"),
        }
    }

    /// Changes an extension for a session. `Ok` means that the receipt of the
    /// order says what became of it.
    pub async fn change_extension(
        &self,
        root: &Joined,
        order: Order,
        machine: &str,
        plugin: &str,
        wish: Wish,
    ) -> std::result::Result<(), Refusal> {
        let m = self.manager()?;
        m.removable(machine, plugin)?;
        let (service, asked) = (root.clone(), order.clone());
        let until = now().saturating_add(APPROVED_MS);
        let right = tokio::task::spawn_blocking(move || service.plugin_right(asked, until))
            .await
            .map_err(|_| why(UNKNOWN))?
            .map_err(|_| {
                (
                    "permission_denied",
                    "this session may not change extensions now".to_owned(),
                )
            })?;
        let (service, asked) = (root.clone(), order.clone());
        let work = tokio::spawn(m.change_for(
            root.clone(),
            order,
            (machine.to_owned(), plugin.to_owned()),
            wish,
            right,
        ));
        match tokio::time::timeout(ANSWER, work).await {
            Ok(Ok(done)) => done,
            Ok(Err(_)) => tokio::task::spawn_blocking(move || failed(&service, &asked, UNKNOWN))
                .await
                .map_err(unclear)?,
            Err(_) => Ok(()),
        }
    }

    /// What the service knows of the changes of one extension.
    pub fn extension_history(
        &self,
        machine: &str,
        plugin: &str,
    ) -> std::result::Result<Value, Refusal> {
        let m = self.manager()?;
        if !self.extension_machines().iter().any(|id| id == machine) {
            return Err(why(Code::NOT_FOUND));
        }
        let kind = m
            .releases
            .iter()
            .map(|r| &r.desired.release)
            .find(|r| r.plugin_id == plugin)
            .map_or(PluginKind::WorkspaceExtension, |r| r.plugin_kind.clone());
        let enabled = self.extension_inventory(machine).is_some();
        history::read(&m.db, machine, plugin, &kind, enabled, true).map_err(why)
    }
}

impl Manager {
    /// The refusals that need no Machine, each with its way out.
    fn removable(&self, machine: &str, plugin: &str) -> std::result::Result<(), Refusal> {
        let Some((_, all)) = self.machines.extension_inventory(machine) else {
            return no("unavailable", "the Machine is unknown or not connected");
        };
        match all.iter().find(|p| p.plugin_id == plugin) {
            None => no("not_found", "this extension is not installed there"),
            Some(p) if !p.plugin_kind.managed() => no(
                "provider_refused",
                "this is a component of Matrix. It comes with a release and is not removed alone",
            ),
            Some(_) => Ok(()),
        }
    }

    async fn change_for(
        self: Arc<Self>,
        root: Joined,
        mut order: Order,
        (machine, plugin): (String, String),
        wish: Wish,
        right: Right,
    ) -> std::result::Result<(), Refusal> {
        // The one it acts on is observed here. `apply` asks again and compares.
        let (target, _) = self.target(&machine, &plugin).await.map_err(why)?;
        let target = digest(&target).map_err(why)?;
        let (action, id, ask) = match wish {
            Wish::Plan => ("uninstall-plan", String::new(), json!({"target":target})),
            Wish::Uninstall(plan) => {
                let removal = json!({"plan_id":plan,"confirm_active_sessions":false});
                let ask = json!({"target":target,"removal":removal});
                ("uninstall", plan, ask)
            }
        };
        let Ok(ask) = serde_json::from_value(ask) else {
            return no(
                "invalid_argument",
                "give the plan_id of plugins.uninstall_plan",
            );
        };
        let approval = Approval::Session(Box::new(right));
        let (m, at) = (self.clone(), (machine.clone(), plugin.clone()));
        let done = apply(m, at.0, at.1, action.into(), approval, ask).await;
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || match done {
            Ok(Some(mut plan)) => {
                let step = plan["plan_id"].as_str().and_then(|id| {
                    let plans = self.plans.lock().ok()?;
                    plans.get(id).map(|(_, step)| step.clone())
                });
                if let Some(step) = step {
                    plan["plugin_version"] = json!(step.plugin_version);
                    plan["generation_digest"] = json!(step.generation_digest);
                    plan["expires_at_ms"] = json!(step.expires_at_ms);
                }
                order.receipt["result"] = plan;
                order.receipt["status"] = json!("accepted");
                order.receipt["http_status"] = json!(200);
                root.keep(&order).map_err(|_| why(UNKNOWN))
            }
            Ok(None) => {
                // The Machine did it. A result that cannot be read now leaves
                // the receipt open, and the history has the result.
                let Ok(receipt) = history::outcome(&db, &id) else {
                    return Ok(());
                };
                order.receipt["result"] = json!({"operation_id":id,"phase":"completed",
                    "provider_id":plugin,"machine_id":machine,"deleted_session_ids":[],
                    "purge_after_ms":0,"machine_receipt":receipt});
                order.receipt["status"] = json!("accepted");
                order.receipt["http_status"] = json!(200);
                // It stays open if this fails. The history has the result.
                let _ = root.plugin_done(&order);
                Ok(())
            }
            Err(code) => failed(&root, &order, code),
        })
        .await
        .map_err(unclear)?
    }
}
