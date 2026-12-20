use super::PoolError;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolGenerationSpec {
    pub generation_id: String,
    pub bundle_cas_digest: String,
    pub skills_manifest_cas_digest: String,
    pub mcp_bindings_cas_digest: String,
    pub memory_mb: u32,
    pub drain_timeout: Duration,
    pub preflight_timeout: Duration,
    pub extra_args: Vec<String>,
}

impl PoolGenerationSpec {
    pub fn validate(&self, max_memory_mb: u32) -> Result<(), PoolError> {
        // The pinned workerd limits isolate memory to 3584 MiB (serve --help).
        if self.memory_mb == 0 || self.memory_mb > max_memory_mb.min(3584) {
            return Err(PoolError::InvalidMemory);
        }
        for (field, digest) in [
            ("generation_id", &self.generation_id),
            ("bundle_cas_digest", &self.bundle_cas_digest),
            (
                "skills_manifest_cas_digest",
                &self.skills_manifest_cas_digest,
            ),
            ("mcp_bindings_cas_digest", &self.mcp_bindings_cas_digest),
        ] {
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err(PoolError::InvalidDigest(field));
            }
        }
        for arg in &self.extra_args {
            let lower = arg.to_ascii_lowercase();
            // Keep config selection and threading under supervisor control.
            if lower.contains("--experimental")
                || lower.contains("workerloader")
                || lower.contains("worker_loader")
                || lower.contains('\0')
                || lower == "--"
                || lower == "-w"
                || lower == "-b"
                || ["--loops", "--multithreaded", "--watch", "--binary"]
                    .contains(&lower.split('=').next().unwrap_or_default())
            {
                return Err(PoolError::ForbiddenArgument);
            }
        }
        Ok(())
    }
}

pub struct WorkerdLaunchConfig<'a> {
    pub generation: &'a PoolGenerationSpec,
    pub max_memory_mb: u32,
    pub require_multithreaded: bool,
}

/// Probe the backend's exact workerd build for effective multithreading.
/// An unavailable or inconclusive probe must return false.
pub trait MultithreadProbe {
    fn supports_multithreaded(&self) -> bool;
}

#[derive(Debug, PartialEq, Eq)]
pub struct WorkerdCommandSpec {
    pub program: &'static str,
    pub args: Vec<String>,
    pub env: [(&'static str, String); 1],
    pub memory_mb: u32,
}

pub struct WorkerdCommandBuilder<'a>(pub &'a dyn MultithreadProbe);

impl WorkerdCommandBuilder<'_> {
    pub fn build(&self, config: &WorkerdLaunchConfig<'_>) -> Result<WorkerdCommandSpec, PoolError> {
        let generation = config.generation;
        generation.validate(config.max_memory_mb)?;
        if config.require_multithreaded && !self.0.supports_multithreaded() {
            return Err(PoolError::MultithreadedUnavailable);
        }
        // The frozen binary config is supplied on stdin. workerd takes its
        // isolate default via the environment, not a serve memory flag.
        let mut args = vec![
            "serve".into(),
            "--multithreaded".into(),
            "--binary".into(),
            "-".into(),
        ];
        args.extend_from_slice(&generation.extra_args);
        Ok(WorkerdCommandSpec {
            program: "workerd",
            args,
            env: [(
                "WORKERD_ISOLATE_MEMORY_MB",
                generation.memory_mb.to_string(),
            )],
            memory_mb: generation.memory_mb,
        })
    }
}
