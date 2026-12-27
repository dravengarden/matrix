use clap::Parser;
use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = match cli::Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) if !error.use_stderr() => error.exit(),
        Err(_) => {
            eprintln!("Invalid arguments. See --help.");
            return ExitCode::from(2);
        }
    };
    let (status, value) = cli
        .output()
        .await
        .unwrap_or_else(|error| (1, serde_json::json!({"tag":"error","rule":error})));
    println!("{value}");
    ExitCode::from(status)
}
