use std::path::PathBuf;

use clap::Parser;

fn compat_env_name(primary: &'static str, legacy: &'static str) -> &'static str {
    if std::env::var_os(primary).is_some() {
        primary
    } else {
        legacy
    }
}

#[derive(Debug, Parser)]
struct Args {
    #[arg(
        long,
        env = compat_env_name(
            "MATRIX_CODE_ADAPTER_SOCKET",
            "COWBOY_CODE_ADAPTER_SOCKET",
        )
    )]
    socket: PathBuf,
    #[arg(
        long = "workspace",
        env = compat_env_name(
            "MATRIX_MACHINE_WORKSPACE",
            "COWBOY_MACHINE_WORKSPACE",
        ),
        value_delimiter = ','
    )]
    workspaces: Vec<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let root = args
        .socket
        .parent()
        .ok_or_else(|| anyhow::anyhow!("adapter socket needs a parent"))?;
    let logs = cowboy::logs::init(
        cowboy::logs::directory(root),
        cowboy::logs::Context {
            service: "cowboy-code-adapter".into(),
            machine: std::env::var("MATRIX_LOGS_MACHINE_ID")
                .or_else(|_| std::env::var("COWBOY_LOGS_MACHINE_ID"))
                .unwrap_or_default(),
            ..Default::default()
        },
    )?
    .track_outcome();
    logs.finish(cowboy::code_adapter::serve(&args.socket, args.workspaces).await)
}
