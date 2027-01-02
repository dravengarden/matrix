//! Old Matrix words over the existing service request and worker gateway.
use super::{Action, Cli, Endpoint, Request, Response, send};
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf};
mod acts;
mod calls;
mod gateway;
use gateway::{Reply, invoke};

#[derive(Parser)]
#[command(name = "matrix")]
struct Matrix {
    #[arg(long)]
    endpoint: Option<Endpoint>,
    #[arg(long)]
    credential_file: Option<PathBuf>,
    #[command(subcommand)]
    action: Command,
}
#[derive(Subcommand)]
enum Command {
    #[command(subcommand)]
    Session(Session),
    #[command(subcommand, visible_alias = "calls")]
    Call(calls::Call),
    Codex(calls::Start),
    Review(calls::Review),
}
#[derive(Subcommand)]
enum Session {
    List {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        outdated: bool,
    },
    Prompt {
        session: String,
        text: String,
        #[arg(long)]
        operation: Option<String>,
        #[arg(long)]
        notify: bool,
        #[arg(long)]
        front: bool,
        #[arg(long,default_value="next_turn",value_parser=["next_turn","wrap_up","current_turn"])]
        delivery: String,
        #[arg(long)]
        target: Option<String>,
    },
    Wait {
        session: String,
        prompt: String,
        #[arg(long,default_value_t=540,value_parser=clap::value_parser!(u64).range(1..=3600))]
        timeout_seconds: u64,
    },
    #[command(flatten)]
    Act(acts::Act),
}
fn mint() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| "operation unavailable")?;
    Ok(format!("op-{:032x}", u128::from_le_bytes(bytes)))
}

pub async fn run(args: &[String]) -> Option<u8> {
    let mut words = args.iter();
    loop {
        match words.next()?.as_str() {
            "--endpoint" | "--credential-file" => {
                words.next()?;
            }
            s if s.starts_with("--endpoint=") || s.starts_with("--credential-file=") => (),
            "session" | "call" | "calls" | "codex" | "review" => break,
            _ => return None,
        }
    }
    let cli = match Matrix::try_parse_from(
        std::iter::once("matrix").chain(args.iter().map(String::as_str)),
    ) {
        Ok(c) => c,
        Err(e) if !e.use_stderr() => e.exit(),
        Err(_) => {
            eprintln!("Invalid arguments. See --help.");
            return Some(2);
        }
    };
    let table = matches!(
        cli.action,
        Command::Session(Session::List { json: false, .. })
    );
    let (code, v) = cli
        .output()
        .await
        .unwrap_or_else(|msg| (1, json!({"error":msg})));
    if table && code == 0 {
        for r in v.as_array()? {
            let get = |k: &str| r[k].as_str().unwrap_or("");
            println!(
                "{}\t{}\t{}\t{}\t{}",
                get("id"),
                get("status"),
                get("machine_id"),
                get("provider"),
                get("title")
            );
        }
    } else {
        println!("{v}");
    }
    Some(code)
}

impl Matrix {
    async fn output(self) -> Result<(u8, Value), String> {
        let owner = |action| {
            Ok::<_, String>(Cli {
                endpoint: self
                    .endpoint
                    .clone()
                    .ok_or("supply --endpoint for an owner request")?,
                credential_file: self.credential_file.clone(),
                action,
            })
        };
        let reply = match self.action {
            Command::Session(Session::List { outdated, .. }) => {
                return Ok((
                    0,
                    list(self.endpoint, self.credential_file, outdated).await?,
                ));
            }
            Command::Session(Session::Act(act)) => {
                if self.endpoint.is_some() || self.credential_file.is_some() {
                    return Err(
                        "this command acts for the session it runs in; leave out --endpoint".into(),
                    );
                }
                return act.run().await;
            }
            Command::Session(Session::Wait {
                session,
                prompt,
                timeout_seconds,
            }) => {
                return owner(Action::Wait {
                    session,
                    prompt,
                    seconds: timeout_seconds,
                })?
                .output()
                .await;
            }
            Command::Session(Session::Prompt {
                session,
                text,
                operation,
                front,
                notify,
                delivery,
                target,
            }) => {
                let supplied = operation.is_some();
                let operation = operation.map_or_else(mint, Ok)?;
                if operation.is_empty()
                    || operation.len() > 128
                    || !operation
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                {
                    return Err("invalid operation".into());
                }
                eprintln!("operation: {operation}");
                if notify || self.endpoint.is_none() {
                    if notify && (delivery != "next_turn" || target.is_some()) {
                        return Err("--notify needs next_turn delivery".into());
                    }
                    let mut input = json!({"session_id":session,"text":text,"delivery":delivery});
                    if notify {
                        input["notify"] = json!(true);
                    }
                    if front {
                        input["front"] = json!(true);
                    }
                    if let Some(raw) = target {
                        input["target"] = target_value(&raw)?;
                    }
                    let v = invoke(
                        "control.apply",
                        json!({"name":"queue.submit","input":input}),
                        Some(&operation),
                    )
                    .await?;
                    return Ok((
                        u8::from(v["state"] != "ok" || v["value"]["status"] != "accepted"),
                        v,
                    ));
                }
                if delivery == "current_turn" || (delivery == "next_turn" && target.is_some()) {
                    return Err("unsupported delivery target".into());
                }
                let mut request = Request::from(Action::Prompt {
                    session: session.clone(),
                    operation: operation.clone(),
                    text,
                });
                if let Request::Prompt(p) = &mut request {
                    p.front = front.then_some(true);
                    if let Some(raw) = target {
                        p.wrap = Some(
                            serde_json::from_value(target_value(&raw)?)
                                .map_err(|_| "invalid target")?,
                        );
                    } else if delivery == "wrap_up" && !supplied {
                        let rows = list(self.endpoint.clone(), self.credential_file.clone(), false)
                            .await?;
                        p.wrap = rows
                            .as_array()
                            .and_then(|v| v.iter().find(|r| r["id"] == session))
                            .and_then(|r| serde_json::from_value(r["wrap"].clone()).ok());
                    }
                }
                if let Err(problem) = request.validate() {
                    return Ok((1, json!(problem)));
                }
                let dest = self
                    .endpoint
                    .ok_or("missing endpoint")?
                    .prepare(self.credential_file.as_deref())?;
                let response = send(&dest, &request).await.map_err(|_| {
                    format!("outcome unknown for {operation}. Check history before retrying.")
                })?;
                return Ok((
                    u8::from(matches!(response, Response::Problem(_))),
                    json!(response),
                ));
            }
            Command::Call(call) => call.run().await?,
            Command::Codex(start) => start.run("codex").await?,
            Command::Review(review) => review.run().await?,
        };
        Ok((u8::from(reply["state"] == "error"), reply))
    }
}
fn target_value(s: &str) -> Reply {
    let (epoch, turn) = s
        .split_once(':')
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        .ok_or("invalid target")?;
    Ok(json!({"worker_epoch":epoch,"turn_id":turn}))
}
async fn list(endpoint: Option<Endpoint>, file: Option<PathBuf>, outdated: bool) -> Reply {
    let mut rows = vec![];
    let mut after = Value::Null;
    loop {
        let mut page = if let Some(ep) = &endpoint {
            let cli = Cli {
                endpoint: ep.clone(),
                credential_file: file.clone(),
                action: Action::List {
                    after: after["position"].as_u64(),
                },
            };
            json!(cli.execute().await?)
        } else {
            if outdated {
                return Err("--outdated needs an owner endpoint".into());
            }
            let args = if after.is_null() {
                json!({})
            } else {
                json!({"after":after})
            };
            invoke("sessions.list", args, None).await?["value"].take()
        };
        for mut r in page["sessions"]
            .take()
            .as_array()
            .ok_or("session list unavailable")?
            .iter()
            .cloned()
        {
            if outdated && r["update"].is_null() {
                continue;
            }
            if r["id"].is_null() {
                r["id"] = r.get("session").unwrap_or(&r["session_id"]).clone();
            }
            if r["status"].is_null() {
                r["status"] = r["activity"].clone();
            }
            r["provider_update_available"] = r["update"].clone();
            rows.push(r);
        }
        if page["next"].is_null() {
            return Ok(Value::Array(rows));
        }
        if page["next"] == after {
            return Err("session cursor did not advance".into());
        }
        after = page["next"].take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_words_and_options() {
        for words in [
            "session list --outdated --json",
            "session wait s op --timeout-seconds 2",
            "session prompt s text --operation op --notify --front",
            "review --task t --base HEAD --notify --risk routine",
            "codex --request-file - --check",
            "call result c",
            "calls wait c --wait-ms 5",
            "session update s --when-idle",
            "session queue-policy s",
        ] {
            assert!(
                Matrix::try_parse_from(std::iter::once("matrix").chain(words.split_whitespace()))
                    .is_ok(),
                "{words}"
            );
        }
        // Nothing is lost by a short command, and no half of a choice is sent.
        for words in [
            "session clear s",
            "session delete s",
            "session update s",
            "session queue-policy s --mode steer",
        ] {
            assert!(
                Matrix::try_parse_from(std::iter::once("matrix").chain(words.split_whitespace()))
                    .is_err(),
                "{words}"
            );
        }
    }
    #[tokio::test]
    async fn owner_session_uses_public_requests_and_replays_once() {
        let app = service::fake::Fake::new("fixture".into(), service::fake::Fixture::Normal);
        let app =
            service::http::router(app).layer(axum::Extension(service::http::Caller::Person {
                subject: "operator".into(),
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let server = tasks::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let args = |s: &str| {
            Matrix::try_parse_from(
                ["matrix", "--endpoint", &addr]
                    .into_iter()
                    .chain(s.split_whitespace()),
            )
            .unwrap()
        };
        let create =
            Cli::try_parse_from(["cli", "--endpoint", &addr, "create", "c", "s", "fixture"])
                .unwrap();
        assert_eq!(create.output().await.unwrap().0, 0);
        for _ in 0..2 {
            let (code, r) = args("session prompt s test --operation p")
                .output()
                .await
                .unwrap();
            assert_eq!(code, 0, "{r}");
        }
        let (_, r) = args("session list --json").output().await.unwrap();
        assert_eq!(r[0]["id"], "s");
        let history = Cli::try_parse_from(["cli", "--endpoint", &addr, "history", "s"]).unwrap();
        assert_eq!(
            history.output().await.unwrap().1["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let (code, _) = args("session wait s p --timeout-seconds 1")
            .output()
            .await
            .unwrap();
        assert_ne!(code, 0);
        server.abort();
    }
}
