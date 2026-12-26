//! The Controller alone writes. Never fall back to a file or replay a POST
//! when the Controller's answer was lost.
use std::{path::Path, time::Duration};

use crate::{
    client_auth_client::{ClientAuthentication, normalized_base_url},
    store::machine_commands::{Command, ENABLED, LOCAL_PATH, OWNER_PATH},
};
use anyhow::{Context as _, Result, ensure};

#[derive(clap::Args)]
pub(super) struct Target {
    /// Controller origin of the signed-in owner.
    #[arg(long,hide = !ENABLED,conflicts_with="local_emergency")]
    origin: Option<String>,
    /// Use the Controller host's private emergency endpoint.
    #[arg(long,hide = !ENABLED)]
    local_emergency: bool,
}

impl Target {
    pub(super) fn selected(&self) -> Result<bool> {
        let given = self.origin.is_some() || self.local_emergency;
        ensure!(
            ENABLED || !given,
            "Machine owner commands are not enabled in this release"
        );
        ensure!(!ENABLED || given, "select --origin or --local-emergency");
        Ok(ENABLED)
    }

    pub(super) async fn send(&self, dir: &Path, command: Command) -> Result<()> {
        let client = reqwest::Client::builder()
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60));
        let request = if self.local_emergency {
            let socket =
                crate::local_operator::directory(dir)?.join(crate::local_operator::SOCKET_NAME);
            client
                .no_proxy()
                .unix_socket(socket)
                .build()?
                .post(format!("http://localhost{LOCAL_PATH}"))
        } else {
            let base = normalized_base_url(self.origin.as_deref().context("missing origin")?)?;
            let url = base.join(OWNER_PATH.trim_start_matches('/'))?;
            let state =
                crate::config::compat::env_os("MATRIX_AUTH_STATE_DIR", "COWBOY_AUTH_STATE_DIR");
            let auth = ClientAuthentication::new(base, None, state.map(Into::into), None)?;
            let authorization = auth
                .authorize(&reqwest::Method::POST, url.path(), None)
                .await?;
            authorization.apply_reqwest(client.build()?.post(url))?
        };
        let response = request
            .json(&command)
            .send()
            .await
            .context("Machine command outcome unknown")?;
        let status = response.status();
        match command {
            Command::Revoke { .. } => ensure!(
                status == reqwest::StatusCode::NO_CONTENT,
                "Machine revocation not confirmed ({status})"
            ),
            Command::Enroll { .. } => {
                ensure!(
                    status == reqwest::StatusCode::OK,
                    "Machine enrollment not confirmed ({status})"
                );
                let body: serde_json::Value = response.json().await?;
                let token = body["token"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .context("missing enrollment token")?;
                println!("{token}");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command as CliCommand};
    use clap::Parser as _;

    #[test]
    fn machine_owner_command_is_dark_and_has_no_implicit_fallback() {
        let args = ["matrix", "machine-revoke", "--machine-id", "sample"];
        let parse =
            |extra: &[&str]| Cli::try_parse_from(args.into_iter().chain(extra.iter().copied()));
        let CliCommand::MachineRevoke(old) = parse(&[]).unwrap().command else {
            panic!()
        };
        assert!(!old.owner.selected().unwrap());
        let CliCommand::MachineRevoke(new) = parse(&["--origin", "https://example.invalid"])
            .unwrap()
            .command
        else {
            panic!()
        };
        assert!(new.owner.selected().is_err());
        assert!(parse(&["--origin", "https://example.invalid", "--local-emergency"]).is_err());
    }
}
