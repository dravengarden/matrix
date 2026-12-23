//! A collector of a test's own. The `vela` command is not part of the build,
//! so tests that need it do nothing where it is missing, as in the Nix sandbox.
use std::path::PathBuf;
use std::process::Stdio;

use tokio::io::{AsyncBufReadExt as _, BufReader};

pub(crate) struct Vela {
    pub(crate) url: String,
    dir: tempfile::TempDir,
    _process: tokio::process::Child,
}

impl Vela {
    pub(crate) async fn start() -> Option<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("vela.toml");
        let data = dir.path().join("data");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(
            &config,
            format!(
                "machine = 'test'\n[server]\nhttp_listen = '127.0.0.1:0'\n\
                 [storage]\ndata_dir = '{}'\n\
                 [signals.logs]\nenabled = true\nsync_interval = '0s'\n",
                data.display()
            ),
        )
        .unwrap();
        let spawned = tokio::process::Command::new("vela")
            .args(["serve", "--config"])
            .arg(&config)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut process = match spawned {
            Ok(process) => process,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skipped: there is no vela command");
                return None;
            }
            Err(error) => panic!("{error}"),
        };
        // It says on which port it listens, so this is never another one.
        let mut stdout = BufReader::new(process.stdout.take().unwrap()).lines();
        let mut stderr = BufReader::new(process.stderr.take().unwrap()).lines();
        let url = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let line = tokio::select! {
                    Ok(Some(line)) = stdout.next_line() => line,
                    Ok(Some(line)) = stderr.next_line() => line,
                    else => panic!("vela serve ended"),
                };
                if let Some((_, url)) = line.split_once("listening on ") {
                    return url.to_owned();
                }
            }
        })
        .await
        .expect("vela serve did not start");
        tokio::spawn(async move { while let Ok(Some(_)) = stderr.next_line().await {} });
        Some(Self {
            url,
            dir,
            _process: process,
        })
    }

    pub(crate) fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }
}
