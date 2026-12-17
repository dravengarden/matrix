use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "cowboy-execution-host",
    version,
    subcommand_negates_reqs = true
)]
struct Args {
    #[command(subcommand)]
    file: Option<cowboy_machine::execution_host::file_helper::Command>,
    #[arg(long, required = true)]
    contract: Option<PathBuf>,
    #[arg(long, required = true)]
    state_dir: Option<PathBuf>,
    #[arg(long)]
    socket: Option<PathBuf>,
    /// The program that creates an isolated session's view.
    #[arg(long)]
    sandbox: Option<PathBuf>,
    #[arg(long, env = cowboy::config::compat::env_name("MATRIX_LOGS_DIR", "COWBOY_LOGS_DIR"))]
    logs_dir: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    // A wrapped native start: join its process tree and become the command,
    // before any argument parsing or runtime setup.
    let raw: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if let Some(code) = cowboy_machine::execution_host::build_slice::dispatch(&raw)? {
        std::process::exit(code);
    }
    if raw
        .get(1)
        .is_some_and(|arg| arg == cowboy_machine::execution_host::process_tree::ENTER_CGROUP)
    {
        let (code, error) = cowboy_machine::execution_host::process_tree::enter_and_exec(&raw[2..]);
        if code == cowboy_machine::execution_host::process_tree::STOPPED_BEFORE_START {
            eprintln!("cowboy-execution-host: the command was stopped before it started");
        } else {
            eprintln!("cowboy-execution-host: cannot run the command: {error}");
        }
        std::process::exit(code);
    }
    if let Some(mode) = raw.get(1) {
        use cowboy_machine::execution_host::{placement, view};
        if mode == placement::ENTER_VIEW {
            let (code, line) = placement::enter_and_exec(&raw[2..]);
            eprintln!("matrix: {line}");
            std::process::exit(code);
        }
        if mode == view::JOIN_VIEW {
            std::process::exit(view::join_and_run(&raw[2..])?);
        }
    }
    let mut args = Args::parse();
    // File utilities are short synchronous processes, not keeper daemons.
    // Avoid creating a Tokio worker thread for every host CPU on each Read.
    if let Some(command) = args.file.take() {
        match cowboy_machine::execution_host::file_helper::run(command) {
            Ok(code) => std::process::exit(code),
            Err(_) => {
                eprintln!("Cowboy target file operation failed");
                std::process::exit(1);
            }
        }
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve(args))
}

async fn serve(args: Args) -> anyhow::Result<()> {
    let contract = args
        .contract
        .ok_or_else(|| anyhow::anyhow!("contract required"))?;
    let state_dir = args
        .state_dir
        .ok_or_else(|| anyhow::anyhow!("state directory required"))?;
    let context = cowboy_machine::execution_host::log_context(&contract)?;
    let logs = cowboy_machine::logs::init(
        args.logs_dir.unwrap_or_else(|| state_dir.join("logs")),
        context,
    )?
    .track_outcome();
    logs.finish(
        cowboy_machine::execution_host::run(cowboy_machine::execution_host::Args {
            contract,
            state_dir,
            socket: args.socket,
            sandbox: args.sandbox,
        })
        .await,
    )
}
