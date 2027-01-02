//! What became of a change whose answer was refused, late or lost. It only
//! reads. The kept step is the proof that its end is not known yet.
use super::*;

/// The Machine starts nothing after the end of a step. Then a step that it does
/// not know was never applied.
const SURE: u64 = 60_000;
/// The open ones are looked at this often.
const LOOK: Duration = Duration::from_secs(10);

/// The exact command of an open change.
#[derive(Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "step", rename_all = "snake_case")]
pub(super) enum Step {
    Install(Box<InstallStep>),
    Uninstall(Box<UninstallStep>),
}

/// The known end of a change.
pub(crate) enum End {
    /// The Machine has it. This is its receipt.
    Applied(Value),
    /// The Machine refused it before it began.
    Rejected(Value),
    /// It had no effect, and is too old to have one now.
    Never,
}

/// What the Machine says of this exact step.
enum Said {
    Applied(Value),
    Rejected(Value),
    /// It began and does not know its own end.
    Broken,
    Unheard,
    /// It is at work, or this is no answer to the question.
    Nothing,
}

impl Step {
    pub(super) fn id(&self) -> &str {
        match self {
            Self::Install(step) => &step.operation_id,
            Self::Uninstall(step) => &step.operation_id,
        }
    }
    pub(super) fn place(&self) -> (&str, &str) {
        match self {
            Self::Install(step) => (&step.machine_id, &step.plugin_id),
            Self::Uninstall(step) => (&step.machine_id, &step.plugin_id),
        }
    }
    pub(super) fn over(&self) -> bool {
        let end = match self {
            Self::Install(step) => step.expires_at_ms,
            Self::Uninstall(step) => step.expires_at_ms,
        };
        now() > u64::try_from(end).unwrap_or(0).saturating_add(SURE)
    }
    fn query(&self, request_id: String) -> Cmd {
        match self {
            Self::Install(step) => Cmd::QueryPluginInstallStep {
                request_id,
                step: step.clone(),
            },
            Self::Uninstall(step) => Cmd::QueryPluginUninstallStep {
                request_id,
                step: step.clone(),
            },
        }
    }
}

impl Said {
    fn of(step: &Step, event: Event) -> Result<Self> {
        Ok(match (step, event) {
            (Step::Install(step), Event::PluginInstallationStep { observation, .. }) => {
                match observation.result {
                    InstallLookup::Found { receipt } => {
                        verify_step(&**step, &receipt.step, &receipt.request_digest)?;
                        let outcome = json!(receipt.outcome);
                        match receipt.outcome {
                            InstallOutcome::Applied { .. } => Self::Applied(outcome),
                            InstallOutcome::Rejected { .. } => Self::Rejected(outcome),
                            InstallOutcome::Unknown { .. } => Self::Broken,
                            InstallOutcome::Pending { .. } => Self::Nothing,
                        }
                    }
                    InstallLookup::NotFound {} => Self::Unheard,
                    InstallLookup::Unavailable { .. } => Self::Nothing,
                }
            }
            (Step::Uninstall(step), Event::PluginUninstallStep { observation, .. }) => {
                match observation.result {
                    StepLookup::Found { receipt } => {
                        verify_step(&**step, &receipt.step, &receipt.request_digest)?;
                        let outcome = json!(receipt.outcome);
                        match receipt.outcome {
                            StepOutcome::Applied {} => Self::Applied(outcome),
                            StepOutcome::Rejected { .. } => Self::Rejected(outcome),
                            StepOutcome::Unknown { .. } => Self::Broken,
                        }
                    }
                    StepLookup::NotFound {} => Self::Unheard,
                    StepLookup::Unavailable { .. } => Self::Nothing,
                }
            }
            _ => Self::Nothing,
        })
    }
}

impl Manager {
    /// The end of a step, if this answer proves one.
    pub(super) async fn end_of(&self, step: &Step, reply: Result<Event>) -> Option<End> {
        match Said::of(step, reply.ok()?).ok()? {
            Said::Applied(receipt) => Some(End::Applied(receipt)),
            Said::Rejected(receipt) => Some(End::Rejected(receipt)),
            Said::Unheard if step.over() => Some(End::Never),
            Said::Broken if step.over() => self.seen(step).await,
            _ => None,
        }
    }

    /// A Machine that takes changes of this extension again has settled it. What
    /// it has now is the end of the step that it lost itself.
    async fn seen(&self, step: &Step) -> Option<End> {
        let (machine, plugin) = step.place();
        let (target, _) = self.target(machine, plugin).await.ok()?;
        Some(match (step, target) {
            (
                Step::Install(step),
                InstallTarget::Installed {
                    revision,
                    generation_digest,
                },
            ) if generation_digest == step.generation_digest => {
                End::Applied(json!(InstallOutcome::Applied { revision }))
            }
            (Step::Uninstall(step), InstallTarget::Installed { revision, .. })
                if step.installation_revision.as_ref() == Some(&revision) =>
            {
                End::Never
            }
            (Step::Uninstall(_), _) => End::Applied(json!(StepOutcome::Applied {})),
            (Step::Install(_), _) => End::Never,
        })
    }

    /// Writes the end of a change into the history, and into the receipt of the
    /// session that asked. It may be written already.
    pub(super) async fn close(&self, id: String, end: End) -> Result<()> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || history::close(&db, &id, &end))
            .await
            .map_err(|_| UNKNOWN)?
    }

    pub(super) async fn reconcile(self: Arc<Self>, mut stop: tokio::sync::watch::Receiver<bool>) {
        while !*stop.borrow() {
            if !self.db.needs_review() {
                self.look().await;
            }
            tokio::select! {
                _ = stop.changed() => break,
                _ = tokio::time::sleep(LOOK) => {}
            }
        }
    }

    async fn look(&self) {
        let db = self.db.clone();
        let Ok(Ok(open)) = tokio::task::spawn_blocking(move || history::open(&db)).await else {
            return;
        };
        for step in open {
            let Ok(request) = nonce() else { return };
            let query = step.query(request.clone());
            let reply = self
                .machines
                .extension_exchange(step.place().0, request, query, REPLY, |_| Ok(None))
                .await;
            if let Some(end) = self.end_of(&step, reply).await {
                // The next look writes it, if this one cannot.
                let _ = self.close(step.id().to_owned(), end).await;
            }
        }
    }
}
