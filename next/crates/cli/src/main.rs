use clap::Parser;
use service::generated::Response;
use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match cli::Cli::parse().execute().await {
        Ok(reply) => {
            println!("{}", serde_json::to_string(&reply).expect("wire response"));
            if matches!(reply, Response::Problem(_)) {
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
