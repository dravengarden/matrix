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
        validate_extra_args(&self.extra_args)
    }
}

fn validate_extra_args(args: &[String]) -> Result<(), PoolError> {
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let value = match arg {
            "--verbose" => continue,
            "-s" | "-S" | "--socket-addr" | "--socket-fd" | "--control-fd" => {
                args.next().ok_or(PoolError::ForbiddenArgument)?
            }
            _ => match arg.split_once('=') {
                Some(("--socket-addr" | "--socket-fd" | "--control-fd", value)) => value,
                _ => return Err(PoolError::ForbiddenArgument),
            },
        };
        // A value cannot introduce another option or a forbidden loader binding.
        let lower = value.to_ascii_lowercase();
        if value.trim().is_empty()
            || value.trim_start().starts_with('-')
            || value.contains('\0')
            || lower.contains("--experimental")
            || lower.contains("workerloader")
            || lower.contains("worker_loader")
            || lower.contains("worker-loader")
        {
            return Err(PoolError::ForbiddenArgument);
        }
    }
    Ok(())
}

pub struct WorkerdLaunchConfig<'a> {
    pub generation: &'a PoolGenerationSpec,
    pub max_memory_mb: u32,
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
    #[cfg(target_os = "linux")]
    pub(super) fn loopback(
        &self,
        generation: &PoolGenerationSpec,
        supplied: &WorkerdCommandSpec,
        config_path: &std::path::Path,
    ) -> Result<WorkerdCommandSpec, PoolError> {
        // Only the backend may supply the socket and frozen config path.
        let mut command = self.build(&WorkerdLaunchConfig {
            generation,
            max_memory_mb: generation.memory_mb,
        })?;
        if &command != supplied || generation.extra_args.iter().any(|arg| arg != "--verbose") {
            return Err(PoolError::ForbiddenArgument);
        }
        let path = config_path.to_str().ok_or(PoolError::ForbiddenArgument)?;
        command.args = Self::serve_args(generation, path);
        command.args.push("--socket-fd=http=0".into());
        Ok(command)
    }

    pub fn build(&self, config: &WorkerdLaunchConfig<'_>) -> Result<WorkerdCommandSpec, PoolError> {
        let generation = config.generation;
        generation.validate(config.max_memory_mb)?;
        if !self.0.supports_multithreaded() {
            return Err(PoolError::MultithreadedUnavailable);
        }
        Ok(WorkerdCommandSpec {
            program: "workerd",
            args: Self::serve_args(generation, "-"),
            env: [(
                "WORKERD_ISOLATE_MEMORY_MB",
                generation.memory_mb.to_string(),
            )],
            memory_mb: generation.memory_mb,
        })
    }

    fn serve_args(generation: &PoolGenerationSpec, config: &str) -> Vec<String> {
        let mut args = vec![
            "serve".into(),
            "--multithreaded".into(),
            "--binary".into(),
            config.into(),
        ];
        args.extend_from_slice(&generation.extra_args);
        args
    }
}
