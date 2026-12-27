use anyhow::{Context, Result, ensure};
use archive::Archive;
use archive_export::{Credential, Old, Options, Served, TRY_GAP, compare, export, resumable};
use clap::{Args, Parser, Subcommand};
use std::{fs, net::SocketAddr, os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};

/// Copy the old server's conversations into a read-only archive.
///
/// Ends with 0 when done, 75 when it stopped early and can go on with the same
/// command, 2 when a comparison found differences.
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Args)]
struct Source {
    /// Loopback address of the old server.
    #[arg(long)]
    server: SocketAddr,
    /// Private file with a device login of the old command line client.
    #[arg(long)]
    credential_file: PathBuf,
    /// Least pause between two requests.
    #[arg(long, default_value_t = 250, value_parser = clap::value_parser!(u64).range(100..=60_000))]
    pause_ms: u64,
    /// Three slower answers in a row, or one five times as slow, end the run.
    #[arg(long, default_value_t = 2000, value_parser = clap::value_parser!(u64).range(100..=12_000))]
    slow_ms: u64,
}

impl Source {
    fn open(&self) -> Result<Old> {
        Old::new(
            self.server,
            Credential::read(&self.credential_file)?,
            Duration::from_millis(self.pause_ms),
            Duration::from_millis(self.slow_ms),
        )
    }
}

#[derive(Subcommand)]
enum Action {
    /// Read new and changed sessions.
    Export {
        #[arg(long)]
        archive: PathBuf,
        #[command(flatten)]
        source: Source,
        /// End the run when less than this stays free on the disk.
        #[arg(long, default_value_t = 20)]
        keep_free_gib: u64,
        /// Read every session again.
        #[arg(long)]
        fresh: bool,
        /// Go on although many archived sessions are gone from the server.
        #[arg(long)]
        accept_removed: bool,
        /// Leave this session out if the server refuses it but not others. Can be
        /// repeated. Without it that takes three runs.
        #[arg(long, value_name = "SESSION")]
        allow_unreadable: Vec<String>,
    },
    /// Check every count and digest of the files.
    Verify {
        #[arg(long)]
        archive: PathBuf,
    },
    /// Compare the old server, the files and what is served.
    Compare {
        #[arg(long)]
        archive: PathBuf,
        /// Also ask the old server, with the same pauses.
        #[arg(long, requires = "credential_file")]
        server: Option<SocketAddr>,
        #[arg(long, requires = "server")]
        credential_file: Option<PathBuf>,
        #[arg(long, default_value_t = 250, value_parser = clap::value_parser!(u64).range(100..=60_000))]
        pause_ms: u64,
        /// Address of the service. Without it the service's reader is used directly.
        #[arg(long, requires = "cookie_file")]
        served: Option<reqwest::Url>,
        /// Public name to ask for at a loopback address.
        #[arg(long, requires = "served")]
        served_host: Option<String>,
        /// Private file with the session cookie value of a signed-in person.
        #[arg(long, requires = "served")]
        cookie_file: Option<PathBuf>,
        /// Sessions whose events are read again in full from a server.
        #[arg(long, default_value_t = 20)]
        samples: usize,
    },
}

async fn run(cli: Cli) -> Result<i32> {
    let mut code = 0;
    let text = match cli.action {
        Action::Export {
            archive,
            source,
            keep_free_gib,
            fresh,
            accept_removed,
            allow_unreadable,
        } => {
            let options = Options {
                archive,
                keep_free: keep_free_gib << 30,
                fresh,
                accept_removed,
                allow_unreadable: allow_unreadable.into_iter().collect(),
                try_gap: TRY_GAP,
            };
            serde_json::to_string_pretty(&export(&mut source.open()?, &options).await?)?
        }
        Action::Verify { archive } => {
            let archive = Archive::open(&archive)?;
            archive.verify()?;
            serde_json::to_string_pretty(&archive.manifest.totals())?
        }
        Action::Compare {
            archive,
            server,
            credential_file,
            pause_ms,
            served,
            served_host,
            cookie_file,
            samples,
        } => {
            let mut old = match (server, credential_file) {
                (Some(server), Some(credential_file)) => Some(
                    Source {
                        server,
                        credential_file,
                        pause_ms,
                        slow_ms: 2000,
                    }
                    .open()?,
                ),
                _ => None,
            };
            let served = match (served, cookie_file) {
                (Some(url), Some(file)) => {
                    let near = url
                        .host_str()
                        .and_then(|host| host.trim_matches(['[', ']']).parse().ok())
                        .is_some_and(|ip: std::net::IpAddr| ip.is_loopback());
                    ensure!(
                        url.scheme() == "https" || near,
                        "the service needs HTTPS or a loopback address"
                    );
                    let mode = fs::metadata(&file)
                        .context("the cookie file is missing")?
                        .permissions()
                        .mode();
                    ensure!(mode & 0o077 == 0, "the cookie must be a private file");
                    Some(Served {
                        url,
                        host: served_host,
                        cookie: fs::read_to_string(file)?.trim().to_owned(),
                    })
                }
                _ => None,
            };
            let report = compare(&archive, old.as_mut(), served.as_ref(), samples).await?;
            code = if report.differences.is_empty() { 0 } else { 2 };
            serde_json::to_string_pretty(&report)?
        }
    };
    println!("{text}");
    Ok(code)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let code = match run(Cli::parse()).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error:#}");
            if resumable(&error) { 75 } else { 1 }
        }
    };
    std::process::exit(code);
}
