#[cfg(all(not(target_env = "msvc"), not(target_family = "wasm")))]
#[global_allocator]
static GLOBAL_ALLOCATOR: cowboy::Jemalloc = cowboy::Jemalloc;

fn main() -> anyhow::Result<()> {
    // Dispatch internal background-command helpers BEFORE creating a Tokio
    // runtime so `__bg-init` executes 100% single-threaded before `unshare`/`fork`.
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(sub) = args.get(1).and_then(|s| s.to_str()) {
        if sub == "__matrix-floor-probe" {
            return check_floor();
        }
        if matches!(sub, "__matrix-floor-plugin" | "__matrix-floor-exec") {
            return run_floor_helper(sub == "__matrix-floor-plugin");
        }
        if sub == matrix_machine::background_commands::init::BG_INIT_SUBCOMMAND {
            let code = matrix_machine::background_commands::init::run_from_args(&args[2..]);
            std::process::exit(code);
        }
        if sub == matrix_machine::background_commands::runner::BG_RUNNER_SUBCOMMAND {
            let code = matrix_machine::background_commands::runner::run_from_args(&args[2..]);
            std::process::exit(code);
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(matrix_machine::machine_cli::run("cowboy-machine"))
}

fn check_floor() -> anyhow::Result<()> {
    std::net::UdpSocket::bind("127.0.0.1:0")?;
    anyhow::ensure!(
        std::net::UdpSocket::bind("[::1]:0")
            .is_err_and(|e| e.raw_os_error() == Some(libc::EAFNOSUPPORT)),
        "unverified address family restriction"
    );
    Ok(())
}
fn run_floor_helper(plugin: bool) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::{
        io::{Read, Write},
        os::unix::process::CommandExt,
    };
    check_floor()?;
    let mut args = std::env::args().skip(2);
    let names: Vec<String> = serde_json::from_str(&args.next().context("missing environment")?)?;
    let env = names
        .into_iter()
        .map(|key| Ok((key.clone(), std::env::var(key)?)))
        .collect::<anyhow::Result<std::collections::BTreeMap<_, _>>>()?;
    let expires_at_ms = if plugin {
        serde_json::from_str(&args.next().context("missing collector deadline")?)?
    } else {
        None
    };
    let program = args.next().context("missing helper command")?;
    if !plugin {
        return Err(std::process::Command::new(program)
            .args(args)
            .env_clear()
            .envs(env)
            .exec()
            .into());
    }
    let mut input = vec![];
    std::io::stdin().read_to_end(&mut input)?;
    let output = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(matrix_machine::plugin_process::run_floor_collector(
            &program,
            &args.collect::<Vec<_>>(),
            &input,
            &env,
            expires_at_ms,
        ));
    let output = matrix_machine::plugin_process::floor_reply::encode(output)?;
    std::io::stdout().write_all(&output.stdout)?;
    std::io::stderr().write_all(&output.stderr)?;
    std::process::exit(output.status.code().unwrap_or(1))
}
