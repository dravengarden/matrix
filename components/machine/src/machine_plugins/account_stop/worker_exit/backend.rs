use super::{
    Deserialize, MachinePluginStore, ProviderAccountId, Result, WorkerExit, ensure, fs, marker_name,
};
#[cfg(test)]
use super::{SessionAgentKey, WorkerBinding};
use crate::machine_protocol::account_scope::Scope;
use anyhow::Context as _;
use cowboy_provider_sdk::backend::{Custody, backend_parts, legacy_backend};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sidecar {
    schema: u16,
    session: String,
    agent_no: u32,
    launch: uuid::Uuid,
    account: ProviderAccountId,
    provider: String,
    version: String,
    digest: String,
    generation: u64,
    backend_id: String,
    custody: Custody,
}

fn name(exit: &WorkerExit) -> String {
    format!(
        "{}-{}-{}.json",
        marker_name(&exit.session),
        exit.agent_no,
        exit.launch
    )
}

impl MachinePluginStore {
    pub(super) fn binding_sidecar(&self, exit: &WorkerExit) -> Result<Option<Scope>> {
        let root = self.auth_base.join("session-account-worker-bindings");
        let file = name(exit);
        for (path, dir) in [(root.clone(), true), (root.join(&file), false)] {
            match fs::symlink_metadata(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                other => {
                    let meta = other?;
                    ensure!(
                        if dir { meta.is_dir() } else { meta.is_file() },
                        "invalid binding namespace"
                    );
                }
            }
        }
        let bytes = crate::machine_plugins::native_identity::read_login_file(&root, &file, 8192)?;
        let data: Sidecar = serde_json::from_slice(&bytes)?;
        let b = exit.binding.as_ref().context("worker binding missing")?;
        ensure!(
            data.schema == 1
                && data.session == exit.session
                && data.agent_no == exit.agent_no
                && data.launch == exit.launch
                && data.account == exit.account
                && data.provider == b.provider
                && data.version == b.version
                && data.digest == b.digest
                && data.generation == b.generation
                && backend_parts(&data.backend_id)
                    .is_some_and(|(runtime, _)| runtime == data.provider),
            "worker binding sidecar mismatch"
        );
        Ok(Some(Scope {
            backend_id: data.backend_id,
            custody: data.custody,
        }))
    }

    pub(super) fn binding_matches_scope(
        &self,
        exit: &WorkerExit,
        expected: Option<&Scope>,
    ) -> Result<bool> {
        let sidecar = self.binding_sidecar(exit)?;
        if sidecar.as_ref() != expected {
            return Ok(false);
        }
        if let Some(binding) = &exit.binding
            && binding.provider == "claude-code"
        {
            return Ok(expected.is_none_or(|scope| {
                legacy_backend(&binding.provider) == Some(&scope.backend_id)
                    && scope.custody == Custody::MachineNative
            }));
        }
        Ok(true)
    }
}

#[cfg(test)]
pub(super) fn exercise() {
    let root = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(
        root.path(),
        crate::machine_protocol::Platform::Linux,
        "x86_64".into(),
    )
    .unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
    store
        .fence_unlaunched_account_session("scope", &account)
        .unwrap();
    let mut exit = store
        .account_worker_exit(&SessionAgentKey::new("scope", 1))
        .unwrap()
        .unwrap();
    exit.unlaunched = false;
    exit.binding = Some(WorkerBinding {
        provider: "claude-code".into(),
        version: "1".into(),
        generation: 2,
        digest: "d".into(),
    });
    let mut scope = Scope {
        backend_id: "claude-code.anthropic".into(),
        custody: Custody::MachineNative,
    };
    assert!(store.binding_matches_scope(&exit, None).unwrap());
    assert!(!store.binding_matches_scope(&exit, Some(&scope)).unwrap());
    let dir = store.auth_base.join("session-account-worker-bindings");
    assert!(!dir.exists());
    fs::create_dir(&dir).unwrap();
    let path = dir.join(name(&exit));
    let mut data = serde_json::json!({"schema":1,"session":"scope","agent_no":1,"launch":exit.launch,"account":account,"provider":"claude-code","version":"1","generation":2,"digest":"d","backend_id":scope.backend_id,"custody":"machine_native"});
    fs::write(&path, data.to_string()).unwrap();
    assert!(store.binding_matches_scope(&exit, Some(&scope)).unwrap());
    assert!(!store.binding_matches_scope(&exit, None).unwrap());
    for field in [
        "account",
        "launch",
        "digest",
        "agent_no",
        "generation",
        "custody",
        "backend_id",
    ] {
        let mut changed = data.clone();
        changed[field] = "invalid".into();
        fs::write(&path, changed.to_string()).unwrap();
        assert!(store.binding_sidecar(&exit).is_err());
    }
    scope.custody = Custody::Portable;
    data["custody"] = "portable".into();
    fs::write(path, data.to_string()).unwrap();
    assert!(!store.binding_matches_scope(&exit, Some(&scope)).unwrap());
}
