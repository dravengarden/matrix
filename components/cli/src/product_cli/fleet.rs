use super::*;

#[derive(Args)]
pub struct FleetArgs {
    #[command(flatten)]
    connect: ConnectArgs,
    #[command(subcommand)]
    command: Fleet,
}

#[derive(Subcommand)]
enum Fleet {
    /// Snapshot registered hosts, workers, changes, jobs and train counts.
    State {
        #[arg(long)]
        repo: Option<String>,
    },
    /// Queue a verification job for a canonical commit.
    Enqueue(Box<Enqueue>),
    /// Print the terminal job and succeed only if verification passed.
    WaitJob {
        job_id: String,
        #[arg(long, default_value_t=600, value_parser=clap::value_parser!(u64).range(1..=86400))]
        timeout_secs: u64,
        #[arg(long, default_value_t=1000, value_parser=clap::value_parser!(u64).range(1..=60000))]
        poll_ms: u64,
    },
}

#[derive(Args, serde::Serialize)]
struct Enqueue {
    #[arg(long)]
    repo: String,
    #[arg(long)]
    candidate_oid: String,
    #[arg(long, default_value = "main")]
    target_branch: String,
    #[arg(long)]
    job_id: Option<String>,
    #[arg(long, default_value="gate_slice", value_parser=["gate_slice","bisect","release_build"])]
    kind: String,
    #[arg(long, default_value = "x86_64-linux")]
    required_arch: String,
    #[arg(long = "required-capability")]
    required_capabilities: Vec<String>,
    #[arg(long, default_value="heavy", value_parser=["light","heavy"])]
    weight: String,
    #[arg(long, default_value_t = 1, allow_negative_numbers = true)]
    priority: i32,
    #[arg(long)]
    speculation_parent_job_id: Option<String>,
}

impl Enqueue {
    fn job(mut self) -> Result<Value> {
        self.job_id
            .get_or_insert_with(|| crate::model::short_id::mint_l("job"));
        // The scheduler calls release builds NixBuild on the wire.
        if self.kind == "release_build" {
            self.kind = "nix_build".into();
        }
        let mut job = serde_json::to_value(self)?;
        job["state"] = json!("queued");
        Ok(job)
    }
}

const STATE: &str = "/api/ci/fleet/state";

pub async fn run(args: FleetArgs) -> Result<()> {
    let client = Client::new(&args.connect)?;
    match args.command {
        Fleet::State { repo } => {
            let path = changes::filtered(STATE, repo, None);
            println!("{}", client.expect(Method::GET, &path, None).await?);
        }
        Fleet::Enqueue(input) => {
            let job = input.job()?;
            let reply = client
                .expect(Method::POST, "/api/ci/jobs", Some(&job))
                .await?;
            let mut receipt: Value = serde_json::from_str(&reply)?;
            receipt["job_id"] = job["job_id"].clone();
            println!("{receipt}");
        }
        Fleet::WaitJob {
            job_id,
            timeout_secs,
            poll_ms,
        } => {
            wait(&client, &job_id, timeout_secs, poll_ms).await?;
        }
    }
    Ok(())
}

async fn wait(client: &Client, id: &str, timeout: u64, poll: u64) -> Result<()> {
    let mut last = None;
    let outcome = tokio::time::timeout(Duration::from_secs(timeout), async {
        loop {
            let text = client.expect(Method::GET, STATE, None).await?;
            let snapshot: Value = serde_json::from_str(&text)?;
            let jobs = snapshot["jobs"].as_array().context("missing fleet jobs")?;
            if let Some(job) = jobs.iter().find(|j| j["job_id"] == id) {
                if matches!(
                    job["state"].as_str(),
                    Some("succeeded" | "failed" | "cancelled_superseded")
                ) {
                    return Ok::<_, anyhow::Error>(job.clone());
                }
                last = Some(job.clone());
            }
            tokio::time::sleep(Duration::from_millis(poll)).await;
        }
    })
    .await;
    let job = match outcome {
        Ok(result) => result?,
        Err(_) => {
            println!(
                "{}",
                last.unwrap_or_else(|| json!({"job_id":id,"state":"timeout"}))
            );
            anyhow::bail!("job {id} timed out after {timeout}s");
        }
    };
    println!("{job}");
    ensure!(
        job["state"] == "succeeded",
        "job {id} ended with {}",
        job["state"]
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn ci_fleet_job_payload() {
    use clap::Parser;
    let parse = |extra: &[&str]| {
        let cli = crate::cli::Cli::try_parse_from(
            [
                "matrix",
                "fleet",
                "enqueue",
                "--repo",
                "demo",
                "--candidate-oid",
                "abc",
            ]
            .into_iter()
            .chain(extra.iter().copied()),
        )
        .unwrap();
        let crate::cli::Command::Fleet(FleetArgs {
            command: Fleet::Enqueue(args),
            ..
        }) = cli.command
        else {
            panic!()
        };
        args.job().unwrap()
    };
    let job = parse(&[]);
    assert!(job["job_id"].as_str().unwrap().starts_with("job-"));
    assert_eq!(job["state"], "queued");
    assert_eq!(job["kind"], "gate_slice");
    assert_eq!(job["target_branch"], "main");
    assert_eq!(job["required_arch"], "x86_64-linux");
    assert_eq!(job["priority"], 1);
    assert_eq!(job["weight"], "heavy");
    let job = parse(&[
        "--job-id",
        "j",
        "--kind",
        "release_build",
        "--required-capability",
        "git",
        "--required-capability",
        "nix",
    ]);
    assert_eq!(job["job_id"], "j");
    assert_eq!(job["kind"], "nix_build");
    assert_eq!(job["required_capabilities"], json!(["git", "nix"]));
}

#[cfg(test)]
#[tokio::test]
async fn ci_fleet_wait_tracks_only_the_requested_job() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let _ = rustls::crypto::ring::default_provider().install_default();
    let first = std::sync::Arc::new(AtomicBool::new(true));
    let app = axum::Router::new().route(
        STATE,
        axum::routing::get(move || {
            let state = if first.swap(false, Ordering::Relaxed) {
                "leased"
            } else {
                "succeeded"
            };
            async move {
                axum::Json(json!({"jobs":[
                    {"job_id":"a","state":"failed"},
                    {"job_id":"b","state":"cancelled_superseded"},
                    {"job_id":"c","state":state}
                ]}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let client = Client::fixture(Url::parse(&format!("http://{}/", listener.local_addr()?))?);
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    wait(&client, "c", 5, 1).await?;
    for id in ["a", "b"] {
        assert!(
            wait(&client, id, 5, 1)
                .await
                .unwrap_err()
                .to_string()
                .contains("ended with")
        );
    }
    assert!(
        wait(&client, "absent", 1, 5000)
            .await
            .unwrap_err()
            .to_string()
            .contains("timed out")
    );
    server.abort();
    Ok(())
}
