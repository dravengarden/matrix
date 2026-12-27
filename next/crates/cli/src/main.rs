use clap::Parser;
use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let (status, value) = cli::Cli::parse()
        .output()
        .await
        .unwrap_or_else(|error| (1, serde_json::json!({"tag":"error","rule":error})));
    println!("{value}");
    ExitCode::from(status)
}
