use clap::Parser;
use std::process::ExitCode;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let Some(id) = args.iter().find(|arg| cli::of_the_old_system(arg)) {
        eprintln!("{id} is a session of the old Matrix. This command knows only the new one.");
        return ExitCode::from(2);
    }
    // A worker has its own command. Its context can belong to the old Matrix.
    if env!("CARGO_BIN_NAME") == "matrix-next"
        && ["MATRIX_CALL_CONTEXT", "COWBOY_CALL_CONTEXT"]
            .iter()
            .any(|name| std::env::var_os(name).is_some())
    {
        eprintln!("This command is for a person and does not run inside a session.");
        return ExitCode::from(2);
    }
    if let [cmd, path, rest @ ..] = args.as_slice()
        && cmd == "account"
    {
        return match service_wire::account(std::path::Path::new(path), rest) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if let Some(result) = cli::legacy::run(&args).await {
        return ExitCode::from(result);
    }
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
