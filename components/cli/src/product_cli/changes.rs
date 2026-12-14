use super::*;
use std::io::Read as _;

#[derive(Args)]
pub struct ChangeArgs {
    #[command(flatten)]
    connect: ConnectArgs,
    #[command(subcommand)]
    command: Change,
}

#[derive(Subcommand)]
enum Change {
    /// Submit the first immutable revision.
    Submit {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        intent: String,
        #[arg(long)]
        revision_oid: String,
        #[arg(long, default_value = "main")]
        target_branch: String,
        #[arg(long,num_args=1..)]
        depends_on: Vec<String>,
        #[arg(long)]
        vasco_spec: Option<String>,
        #[arg(long,default_value="routine",value_parser=["routine","high","critical"])]
        risk_tier: String,
    },
    /// Append an immutable revision.
    Revise {
        change_id: String,
        #[arg(long)]
        revision_oid: String,
    },
    /// Approve the specified immutable revision.
    Approve {
        change_id: String,
        #[arg(long)]
        revision: u32,
    },
    /// Withdraw a pending change.
    Withdraw { change_id: String },
    /// Show one change or filter the registry.
    Status {
        #[arg(conflicts_with_all=["repo","state"])]
        change_id: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        state: Option<String>,
    },
    /// Submit an AtomicBundle JSON document from a file or stdin (-).
    Bundle {
        #[arg(long)]
        file: PathBuf,
    },
    /// Wait for integration, failure or timeout.
    Wait {
        change_id: String,
        #[arg(long,default_value_t=600,value_parser=clap::value_parser!(u64).range(1..=86400))]
        timeout_secs: u64,
        #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u64).range(1..=60000))]
        poll_ms: u64,
    },
}

const BASE: &str = "/api/ci/changes";
fn path(id: &str) -> Result<String> {
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "invalid change id"
    );
    Ok(format!("{BASE}/{id}"))
}
pub(super) fn filtered(base: &str, repo: Option<String>, state: Option<String>) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if let Some(repo) = repo {
        query.append_pair("repo", &repo);
    }
    if let Some(state) = state {
        query.append_pair("state", &state);
    }
    let query = query.finish();
    if query.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{query}")
    }
}
fn bundle(file: &std::path::Path) -> Result<Value> {
    let reader: Box<dyn std::io::Read> = if file == std::path::Path::new("-") {
        Box::new(std::io::stdin())
    } else {
        Box::new(std::fs::File::open(file)?)
    };
    let mut bytes = Vec::new();
    reader.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "bundle exceeds 64 KiB");
    Ok(serde_json::from_slice(&bytes)?)
}
pub async fn run(args: ChangeArgs) -> Result<()> {
    let client = Client::new(&args.connect)?;
    let (method, url, body) = match args.command {
        Change::Submit {
            repo,
            intent,
            revision_oid,
            target_branch,
            depends_on,
            vasco_spec,
            risk_tier,
        } => (
            Method::POST,
            BASE.into(),
            Some(
                json!({"repo":repo,"intent":intent,"revision_oid":revision_oid,"target_branch":target_branch,"depends_on":depends_on,"vasco_spec":vasco_spec,"risk_tier":risk_tier}),
            ),
        ),
        Change::Revise {
            change_id,
            revision_oid,
        } => (
            Method::POST,
            format!("{}/revise", path(&change_id)?),
            Some(json!({"revision_oid":revision_oid})),
        ),
        Change::Approve {
            change_id,
            revision,
        } => (
            Method::POST,
            format!("{}/approve", path(&change_id)?),
            Some(json!({"revision":revision})),
        ),
        Change::Withdraw { change_id } => (
            Method::POST,
            format!("{}/withdraw", path(&change_id)?),
            None,
        ),
        Change::Status {
            change_id,
            repo,
            state,
        } => (
            Method::GET,
            match change_id {
                Some(id) => path(&id)?,
                None => filtered(BASE, repo, state),
            },
            None,
        ),
        Change::Bundle { file } => (Method::POST, "/api/ci/bundles".into(), Some(bundle(&file)?)),
        Change::Wait {
            change_id,
            timeout_secs,
            poll_ms,
        } => return wait(&client, &change_id, timeout_secs, poll_ms).await,
    };
    println!("{}", client.expect(method, &url, body.as_ref()).await?);
    Ok(())
}

async fn wait(client: &Client, id: &str, timeout: u64, poll: u64) -> Result<()> {
    let url = path(id)?;
    let outcome = tokio::time::timeout(Duration::from_secs(timeout), async {
        loop {
            let text = client.expect(Method::GET, &url, None).await?;
            let value: Value = serde_json::from_str(&text)?;
            if matches!(
                value["state"].as_str(),
                Some("Integrated" | "Blocked" | "Withdrawn")
            ) {
                return Ok::<_, anyhow::Error>(value);
            }
            tokio::time::sleep(Duration::from_millis(poll)).await;
        }
    })
    .await;
    let value = match outcome {
        Ok(result) => result?,
        Err(_) => json!({"change_id":id,"state":"Timeout","timeout_secs":timeout}),
    };
    println!("{value}");
    ensure!(
        value["state"] == "Integrated",
        "change {id} ended with {}",
        value["state"]
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    #[test]
    fn ci_cli_parses_commands() {
        for line in [
            "change submit --repo a --intent b --revision-oid c --depends-on d e --risk-tier critical --target-branch dev --vasco-spec spec",
            "change revise a --revision-oid b",
            "change approve a --revision 1",
            "fleet enqueue --repo demo --candidate-oid abc",
            "fleet wait-job job-abc --timeout-secs 5 --poll-ms 200",
            "change withdraw a",
            "change status",
            "change status a",
            "change status --repo a --state Queued",
            "change bundle --file -",
            "change wait a --timeout-secs 10 --poll-ms 100",
            "fleet state --repo a",
        ] {
            crate::cli::Cli::try_parse_from(
                std::iter::once("matrix").chain(line.split_whitespace()),
            )
            .unwrap();
        }
        assert!(
            crate::cli::Cli::try_parse_from(["matrix", "change", "wait", "a", "--poll-ms", "0"])
                .is_err()
        );
        assert_eq!(
            filtered(BASE, Some("a&b".into()), None),
            "/api/ci/changes?repo=a%26b"
        );
        assert!(path("../x").is_err());
    }
}
