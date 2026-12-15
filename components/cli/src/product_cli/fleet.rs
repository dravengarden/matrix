use super::*;
use std::ffi::OsString;
use std::io::Write;
use tokio::process::Command;

#[derive(Args)]
pub struct FleetArgs {
    #[command(subcommand)]
    command: Fleet,
}

#[derive(Subcommand)]
enum Fleet {
    /// Run fleet status.
    State(Forward),
    /// Run fleet enqueue.
    Enqueue(Forward),
    /// Run fleet wait-job.
    WaitJob(Forward),
}

#[derive(Args)]
#[command(disable_help_flag = true)]
struct Forward {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<OsString>,
}

impl Fleet {
    fn prepare(self, mut stderr: impl Write) -> Result<Command> {
        let (name, forward) = match self {
            Self::State(args) => ("status", args),
            Self::Enqueue(args) => ("enqueue", args),
            Self::WaitJob(args) => ("wait-job", args),
        };
        writeln!(
            stderr,
            "matrix fleet is deprecated. Use `fleet {name}` or https://fleet.stormbird.xyz"
        )?;
        let mut command = Command::new("fleet");
        command.arg(name).args(forward.args);
        Ok(command)
    }
}

pub async fn run(args: FleetArgs) -> Result<()> {
    let mut command = args.command.prepare(std::io::stderr())?;
    let status = command.status().await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            anyhow!("fleet not found on PATH. Install the standalone Fleet CLI and add it to PATH.")
        } else {
            anyhow!(err).context("could not run fleet")
        }
    })?;
    ensure!(status.success(), "fleet exited with {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn prepare(args: &[&str]) -> (Command, String) {
        let cli = crate::cli::Cli::try_parse_from(
            ["matrix", "fleet"].into_iter().chain(args.iter().copied()),
        )
        .unwrap();
        let crate::cli::Command::Fleet(args) = cli.command else {
            panic!("expected fleet");
        };
        let mut stderr = Vec::new();
        let command = args.command.prepare(&mut stderr).unwrap();
        (command, String::from_utf8(stderr).unwrap())
    }

    #[test]
    fn maps_commands_and_preserves_trailing_arguments() {
        for (legacy, current) in [
            ("state", "status"),
            ("enqueue", "enqueue"),
            ("wait-job", "wait-job"),
        ] {
            let (command, _) = prepare(&[legacy, "--repo", "a b", "--priority", "-1"]);
            let command = command.as_std();
            assert_eq!(command.get_program(), "fleet");
            assert!(
                command
                    .get_args()
                    .eq([current, "--repo", "a b", "--priority", "-1"])
            );
        }
    }

    #[test]
    fn shows_shim_help_but_forwards_subcommand_help() {
        let error = crate::cli::Cli::try_parse_from(["matrix", "fleet", "--help"])
            .err()
            .expect("expected help");
        assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
        let (command, _) = prepare(&["wait-job", "--help"]);
        assert!(command.as_std().get_args().eq(["wait-job", "--help"]));
    }

    #[test]
    fn writes_one_deprecation_line_before_launch() {
        let (_, stderr) = prepare(&["state"]);
        assert_eq!(
            stderr,
            "matrix fleet is deprecated. Use `fleet status` or https://fleet.stormbird.xyz\n"
        );
    }
}
