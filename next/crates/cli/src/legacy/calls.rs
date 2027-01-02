//! Keep the request ID through the private gateway. Only reads can repeat.
use super::*;
use clap::Args;
use std::{
    io::IsTerminal,
    time::{Duration, Instant},
};

#[derive(Subcommand)]
pub(super) enum Call {
    Start {
        #[arg(long,value_parser=["codex","auto","antigravity"])]
        provider: String,
        #[command(flatten)]
        start: Start,
    },
    Capabilities,
    List,
    Inspect {
        call_id: String,
    },
    Wait {
        call_id: String,
        #[arg(long,visible_alias="wait-ms",default_value_t=30000,value_parser=clap::value_parser!(u64).range(0..=3600000))]
        timeout_ms: u64,
    },
    Result {
        call_id: String,
    },
    Cancel {
        call_id: String,
    },
    Observe {
        request_id: String,
    },
}
#[derive(Args)]
pub(super) struct Start {
    /// A schema 1 request file, or - for standard input.
    #[arg(long)]
    request_file: PathBuf,
    #[arg(long)]
    check: bool,
    #[arg(long,default_value_t=30000,value_parser=clap::value_parser!(u64).range(0..=60000))]
    wait_ms: u64,
    #[arg(long)]
    preset: Option<String>,
    #[arg(long)]
    notify: bool,
}
#[derive(Args)]
pub(super) struct Review {
    #[arg(long)]
    title: Option<String>,
    #[arg(long)]
    reason: Option<String>,
    #[arg(long)]
    root: Option<PathBuf>,
    #[arg(long, requires = "base")]
    task: Option<String>,
    #[arg(long, requires = "task")]
    base: Option<String>,
    #[arg(long, requires = "task")]
    fresh: bool,
    #[arg(long)]
    design: bool,
    /// The user asked for this review: a preset that needs the owner is asked
    /// for in Matrix, and the command waits for the answer.
    #[arg(long)]
    ask: bool,
    #[arg(long,default_value="auto",value_parser=["auto","codex","antigravity"])]
    agent: String,
    #[arg(long)]
    preset: Option<String>,
    #[arg(long,value_parser=["high","routine"])]
    risk: Option<String>,
    #[arg(long)]
    notify: bool,
    #[arg(long,default_value_t=20,value_parser=clap::value_parser!(u64).range(1..=60))]
    timeout_min: u64,
}
fn input(source: impl Read) -> Result<String, String> {
    let mut data = String::new();
    source
        .take(262145)
        .read_to_string(&mut data)
        .map_err(|_| "input_unreadable")?;
    if data.len() > 262144 {
        return Err("request_too_large".into());
    }
    Ok(data)
}
fn unwrap(mut reply: Value) -> Value {
    if reply["state"] == "ok" && reply["value"].is_object() {
        let mut body = reply["value"].take();
        body["schema"] = json!(1);
        return body;
    }
    reply
}
async fn wait(id: &str, ms: u64) -> Reply {
    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        let slice = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(59000);
        let reply =
            unwrap(invoke("calls.wait", json!({"call_id":id,"timeout_ms":slice}), None).await?);
        if reply["state"] != "running" || Instant::now() >= deadline {
            return Ok(reply);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
async fn submit(action: &str, mut args: Value, op: &str, ms: u64) -> Reply {
    args.as_object_mut()
        .ok_or("invalid request")?
        .retain(|_, v| !v.is_null());
    eprintln!("operation: {op}");
    let mut reply = unwrap(invoke(action, args, Some(op)).await?);
    if let Some(id) = reply["call"].as_str().map(str::to_owned) {
        reply["call_id"] = json!(id);
        reply["state"] = json!(match reply["state"].as_str() {
            Some("open") => "running",
            Some("finished") => "completed",
            Some("stopped") => "cancelled",
            Some("failed") => "failed",
            _ => "waiting_input",
        });
    }
    if ms != 0 && reply["state"] == "running" {
        let id = reply["call_id"].as_str().ok_or("outcome_unknown")?;
        eprintln!("call: {id}");
        return wait(id, ms).await;
    }
    Ok(reply)
}
impl Call {
    pub(super) async fn run(self) -> Reply {
        let (action, args) = match self {
            Self::Start { provider, start } => return start.run(&provider).await,
            Self::Capabilities => ("calls.capabilities", json!({})),
            Self::List => ("calls.list", json!({})),
            Self::Inspect { call_id } => ("calls.inspect", json!({"call_id":call_id})),
            Self::Wait {
                call_id,
                timeout_ms,
            } => return wait(&call_id, timeout_ms).await,
            Self::Result { call_id } => ("calls.result", json!({"call_id":call_id,"chars":12000})),
            Self::Cancel { call_id } => {
                return invoke("calls.cancel", json!({"call_id":call_id}), Some(&call_id))
                    .await
                    .map(unwrap);
            }
            Self::Observe { request_id } => ("calls.observe", json!({"request_id":request_id})),
        };
        invoke(action, args, None).await.map(unwrap)
    }
}
impl Start {
    pub(super) async fn run(self, provider: &str) -> Reply {
        let text = if self.request_file.as_os_str() == "-" {
            input(std::io::stdin())?
        } else {
            input(std::fs::File::open(self.request_file).map_err(|_| "input_unreadable")?)?
        };
        let req: Value = serde_json::from_str(&text).map_err(|_| "invalid_request")?;
        let id = req["request_id"].as_str().ok_or("invalid_request")?;
        let args = request(&req, provider, self.preset, self.notify).ok_or("invalid_request")?;
        if self.check {
            return Ok(
                json!({"schema":1,"provider":provider,"request_id":id,"state":"validated","authorized":false}),
            );
        }
        submit(
            "calls.start",
            args,
            id,
            if self.notify { 0 } else { self.wait_ms },
        )
        .await
    }
}
fn only(v: &Value, names: &str) -> bool {
    v.as_object()
        .is_some_and(|v| v.keys().all(|k| names.split_whitespace().any(|n| n == k)))
}
fn request(r: &Value, provider: &str, preset: Option<String>, notify: bool) -> Option<Value> {
    let id = r["request_id"].as_str()?;
    let c = &r["context"];
    let labels = &r["labels"];
    let child = match r["conversation"]["mode"].as_str()? {
        "fresh" if only(&r["conversation"], "mode") => None,
        "continue" if only(&r["conversation"], "mode child_session_id") => {
            Some(r["conversation"]["child_session_id"].as_str()?)
        }
        _ => return None,
    };
    if !only(
        r,
        "schema request_id purpose instruction context access conversation labels output",
    ) || r["schema"] != 1
        || id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        || !matches!(
            r["purpose"].as_str(),
            Some("analysis" | "review" | "design_review" | "image_generate" | "image_edit")
        )
        || r["instruction"].as_str()?.trim().is_empty()
        || r["access"] != "read-only"
        || !only(c, "scope files sessions root")
        || c["scope"] != "current-worktree"
        || r.get("output")
            .is_some_and(|v| v != &json!({"format":"text"}))
        || (!labels.is_null() && !only(labels, "notify title selection_reason review_risk"))
    {
        return None;
    }
    if matches!(r["purpose"].as_str(), Some("image_generate" | "image_edit")) {
        if preset.is_some()
            || !matches!(provider, "auto" | "codex")
            || !only(c, "scope files")
            || (!labels.is_null() && !only(labels, "title notify"))
        {
            return None;
        }
        return Some(
            json!({"provider":provider,"purpose":r["purpose"],"instruction":r["instruction"],
            "files":c["files"],"child_session_id":child,"title":labels["title"],"notify":notify || labels["notify"]=="parent"}),
        );
    }
    Some(
        json!({"provider":provider,"preset":preset,"purpose":r["purpose"],"instruction":r["instruction"],
        "child_session_id":child,"files":c["files"],"sessions":c["sessions"],"root":c["root"],"notify":notify||labels["notify"]=="parent",
        "title":labels["title"],"reason":labels["selection_reason"],"risk":labels["review_risk"]}),
    )
}
fn git(root: Option<&PathBuf>, args: &[&str], fault: &str) -> Result<String, String> {
    let mut command = std::process::Command::new("git");
    if let Some(root) = root {
        command.current_dir(root);
    }
    let done = command.args(args).output().map_err(|_| fault)?;
    let text = String::from_utf8(done.stdout).map_err(|_| fault)?;
    if !done.status.success() || text.trim().is_empty() {
        return Err(fault.into());
    }
    Ok(text.trim_end_matches('\n').to_owned())
}
/// The session decides whether reviews run. An agent that chose to ask needs
/// only to know that it goes on without one.
fn skipped(reply: &Value) -> Option<String> {
    let code = reply["error"]["code"].as_str()?;
    let why = match code {
        "reviews_disabled" | "calls_list_only" | "calls_declined" => {
            "reviews are off for this session"
        }
        "concurrency_limit" | "call_limit" => "review budget reached",
        _ => return None,
    };
    Some(format!("skipped: {why} ({code})"))
}
impl Review {
    pub(super) async fn run(self) -> Reply {
        let focus = if std::io::stdin().is_terminal() {
            None
        } else {
            Some(input(std::io::stdin())?).filter(|s| !s.trim().is_empty())
        };
        let root = match self.root {
            Some(root) if root.is_absolute() => Some(root),
            Some(_) => return Err("invalid root".into()),
            // A review without a base reads the whole worktree of the session.
            None if self.base.is_none() => None,
            None => Some(
                git(
                    None,
                    &["rev-parse", "--show-toplevel"],
                    "not a Git worktree",
                )?
                .into(),
            ),
        };
        let base = match (&root, &self.base) {
            (Some(root), Some(base)) if !base.starts_with('-') => Some(git(
                Some(root),
                &["merge-base", "HEAD", base],
                "base unavailable",
            )?),
            (_, Some(_)) => return Err("invalid base".into()),
            _ => None,
        };
        let args = json!({"provider":self.agent,"preset":self.preset,"reason":self.reason,"title":self.title,
            "design":self.design,"focus":focus,"risk":self.risk,"notify":self.notify,"root":root,
            "task":self.task,"base":base,"fresh":self.fresh,"ask":self.ask});
        let operation = mint()?;
        let until = Instant::now() + Duration::from_secs(600);
        let wait = if self.notify {
            0
        } else {
            self.timeout_min * 60000
        };
        let response = loop {
            let reply = submit("review.start", args.clone(), &operation, wait).await?;
            // The same operation asks the owner once, and has the call after an answer.
            if self.notify || reply["approval"] != "pending" || Instant::now() >= until {
                break reply;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        };
        if let Some(line) = skipped(&response) {
            return Ok(json!({"state":"skipped","message":line}));
        }
        if !self.notify && response["state"] == "completed" {
            return Call::Result {
                call_id: response["call_id"]
                    .as_str()
                    .ok_or("missing call")?
                    .to_owned(),
            }
            .run()
            .await;
        }
        Ok(response)
    }
}

#[test]
fn requests_keep_the_child_context_and_reject_wider_access() {
    let mut r = json!({"schema":1,"request_id":"a","purpose":"analysis","instruction":"read","context":{"scope":"current-worktree","files":["test"]},"access":"read-only","conversation":{"mode":"continue","child_session_id":"child"}});
    let args = request(&r, "codex", None, true).unwrap();
    assert_eq!(args["child_session_id"], "child");
    assert_eq!(args["files"], json!(["test"]));
    assert_eq!(args["notify"], true);
    r["access"] = json!("full");
    assert!(request(&r, "codex", None, true).is_none());
}

#[test]
fn image_request_does_not_drop_context_or_change_profile() {
    let mut r = json!({"schema":1,"request_id":"a","purpose":"image_generate","instruction":"paint","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}});
    assert_eq!(
        request(&r, "codex", None, false).unwrap()["purpose"],
        "image_generate"
    );
    r["purpose"] = json!("image_edit");
    r["context"]["files"] = json!(["input.png"]);
    r["conversation"] = json!({"mode":"continue","child_session_id":"child"});
    let edit = request(&r, "codex", None, false).unwrap();
    assert_eq!(edit["purpose"], "image_edit");
    assert_eq!(edit["files"], json!(["input.png"]));
    assert_eq!(edit["child_session_id"], "child");
    r["context"]["root"] = json!("/other");
    assert!(request(&r, "codex", None, false).is_none());
}
