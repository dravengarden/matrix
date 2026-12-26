//! A single proposed release, scoped to a fake session for the duration of a test.
//! No configuration or persisted row selects a release.

use super::StoredSession;
use crate::transcript::import::Gate;

#[derive(Clone, Copy, Debug)]
pub enum Candidate {
    // The proxy serializes load/resume and checks a managed resume against
    // the exact native ID. Never substitute a fresh conversation on restart.
    Antigravity,
    // Pi loads its own saved session by ACP ID. A Codex rollout is not evidence.
    PiOpenAi,
    // The same Pi loader checks the saved model against this plug-in.
    PiGemini,
    // Pi state belongs to this plug-in even when another harness uses the same model.
    PiDeepSeek,
    // Keep the harness session and its cwd. The adapter also emits ACP plan rows.
    DeepSeekHarness,
}

impl Candidate {
    const fn providers(self) -> &'static [&'static str] {
        match self {
            Self::Antigravity => &["antigravity"],
            Self::PiOpenAi => &["matrix-pi-openai"],
            Self::PiGemini => &["matrix-pi-gemini"],
            Self::PiDeepSeek => &["matrix-pi-deepseek"],
            Self::DeepSeekHarness => &["deepseek-harness"],
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        self.providers()[0]
    }

    /// Keep the ordinary reader floor and the protected-provider veto.
    #[must_use]
    pub fn transcript(self, gate: Gate) -> Gate {
        gate.moving(self.providers())
    }

    /// Only a Hub with a resumable conversation can supply this evidence.
    pub async fn rehearse<T>(
        self,
        session: &str,
        resume: Option<String>,
        work: impl Future<Output = T>,
    ) -> T {
        let evidence = Evidence {
            candidate: self,
            session: session.to_owned(),
            resume,
        };
        TRIAL.scope(evidence, work).await
    }
}

struct Evidence {
    candidate: Candidate,
    session: String,
    resume: Option<String>,
}

tokio::task_local! { static TRIAL: Evidence; }

pub(crate) fn allowed(stored: &StoredSession) -> Option<&'static [&'static str]> {
    TRIAL
        .try_with(|trial| {
            let column = |name: &str| stored.columns.get(name).and_then(serde_json::Value::as_str);
            let native = trial.resume.as_deref()?;
            (stored.id == trial.session
                && !native.trim().is_empty()
                && column("agent_session_id") == Some(native)
                && column("provider") == Some(trial.candidate.name()))
            .then(|| trial.candidate.providers())
        })
        .ok()
        .flatten()
}
