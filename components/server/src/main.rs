use clap::Parser;
use matrix_cli::cli::Cli;
use matrix_server_runtime::server::persistence_lifetime::FatalPersistenceTeardown;

#[cfg(all(not(target_env = "msvc"), not(target_family = "wasm")))]
#[global_allocator]
static GLOBAL_ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn tokio_worker_threads_for(configured: Option<&str>, parallelism: Option<usize>) -> usize {
    configured
        .and_then(|value| value.parse().ok())
        .unwrap_or_else(|| parallelism.map(|n| n.clamp(4, 8)).unwrap_or(4))
        .clamp(1, 16)
}

fn tokio_worker_threads() -> usize {
    tokio_worker_threads_for(
        cowboy::config::compat::tokio_workers().as_deref(),
        std::thread::available_parallelism().ok().map(usize::from),
    )
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("view-release")) {
        let args: Vec<_> = std::env::args().skip(2).collect();
        let result = matrix_server_runtime::server::upgrade_api::view_release(&args);
        if args == ["sign"]
            && let Err(ref refusal) = result
        {
            eprintln!("{refusal}");
            std::process::exit(1);
        }
        return result;
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("view-review-reset")) {
        return matrix_server_runtime::view_review::reset_command(
            &std::env::args().skip(2).collect::<Vec<_>>(),
        );
    }
    matrix_server_runtime::server::startup_phases::begin();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(tokio_worker_threads())
        .enable_all()
        .build()?;
    let result = runtime.block_on(async move {
        matrix_server::install_controller_hooks();
        Cli::parse().run().await
    });
    finish_invocation(result)
}

fn finish_invocation(result: anyhow::Result<()>) -> anyhow::Result<()> {
    if let Err(error) = &result
        && let Some(fatal) = error.downcast_ref::<FatalPersistenceTeardown>()
    {
        // The primary runtime may still own an unreapable GC poll. Exit
        // before its destructor can block the fatal Controller shutdown.
        eprintln!("{fatal}");
        std::process::exit(1);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn tokio_worker_threads_defaults_to_bounded_parallelism_and_respects_override() {
        assert_eq!(tokio_worker_threads_for(None, Some(24)), 8);
        assert_eq!(tokio_worker_threads_for(None, Some(2)), 4);
        assert_eq!(tokio_worker_threads_for(None, None), 4);
        assert_eq!(tokio_worker_threads_for(Some("12"), Some(24)), 12);
        assert_eq!(tokio_worker_threads_for(Some("0"), Some(24)), 1);
        assert_eq!(tokio_worker_threads_for(Some("64"), Some(24)), 16);
    }

    #[test]
    fn fatal_persistence_exit_does_not_wait_for_primary_runtime_drop() {
        const CHILD: &str = "MATRIX_TEST_FATAL_PERSISTENCE_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let (_release, block) = std::sync::mpsc::channel::<()>();
            let result = runtime.block_on(async {
                let (entered, ready) = tokio::sync::oneshot::channel();
                tokio::spawn(async move {
                    entered.send(()).unwrap();
                    let _ = block.recv();
                });
                ready.await.unwrap();
                Err(FatalPersistenceTeardown::NativeGc.into())
            });
            finish_invocation(result).unwrap();
            unreachable!("fatal teardown must exit before dropping the runtime");
        }

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::fatal_persistence_exit_does_not_wait_for_primary_runtime_drop",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= until {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("fatal process did not exit before the runtime-drop watchdog");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("fatal Controller teardown failure")
        );
    }
}
