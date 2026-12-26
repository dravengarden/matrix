use super::*;
use crate::managed_calls::{
    cli::{exchange, wiring},
    protocol::Action,
};

pub(super) async fn run(connect: &ConnectArgs, command: SessionCommand) -> Result<()> {
    let SessionCommand::New {
        provider,
        cwd,
        machine,
        runtime_machine,
        subscription,
        dir,
        preset,
        top_level,
    } = command
    else {
        unreachable!()
    };
    let mut body =
        json!({"provider":provider.unwrap_or_default(),"cwd":cwd,"folder_id":dir,"preset":preset});
    if let Some(machine) = machine {
        body["machine_id"] = json!(machine);
    }
    if let Some(runtime) = runtime_machine {
        body["runtime_machine_id"] = json!(runtime);
    }
    if let Some(account) = subscription {
        body["provider_account_id"] = json!(account);
    }

    if top_level
        || (std::env::var_os("MATRIX_CALL_CONTEXT").is_none()
            && std::env::var_os(crate::execution_protocol::CALL_CONTEXT_ENV).is_none())
    {
        println!(
            "{}",
            Client::new(connect)?
                .expect(Method::POST, "/api/sessions", Some(&body))
                .await?
        );
        return Ok(());
    }
    // A broken context must never silently fall back to the device login.
    let context = wiring().map_err(|code| anyhow!("session call context: {code}"))?;
    body.as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    if body["provider"] == "" {
        body.as_object_mut().unwrap().remove("provider");
    }
    let operation = crate::model::short_id::mint_l("op");
    eprintln!("operation: {operation}");
    let action = Action::AgentInvoke {
        action: "control.apply".into(),
        arguments: json!({"name":"sessions.create","input":{"body":body}}),
        operation: Some(operation.clone()),
        peer_wait_ms: None,
    };
    let mut reply = exchange(context.clone(), action, 0).await;
    // Preparation can outlast the initial response. Observe the original
    // operation only, so slow creation can still print its session id.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while reply["state"] == "ok"
        && reply["value"]["status"] == "pending"
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let observe = Action::AgentInvoke {
            action: "receipts.get".into(),
            arguments: json!({"domain":"control","operation":operation}),
            operation: None,
            peer_wait_ms: None,
        };
        reply = exchange(context.clone(), observe, 0).await;
    }
    let receipt = &reply["value"];
    if reply["state"] != "ok"
        || !reply["error"].is_null()
        || receipt["status"] != "accepted"
        || !receipt["result"]["session_id"].is_string()
    {
        println!("{reply}");
        bail!("creation unconfirmed; check the operation before retrying");
    }
    println!("{}", receipt["result"]);
    Ok(())
}

#[cfg(test)]
mod nested_tests {
    use super::*;
    use clap::Parser;
    use std::os::unix::fs::PermissionsExt as _;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    #[derive(Parser)]
    struct Command {
        #[command(flatten)]
        args: SessionArgs,
    }

    #[tokio::test]
    async fn nested_new_routing() {
        // Isolate the CLI environment from the test runner and any real login.
        if let Ok(case) = std::env::var("TEST_NEW_ROUTE") {
            let mut args = vec!["session", "new", "codex", "--machine", "build"];
            if case == "opt-out" {
                args.push("--top-level");
            }
            let result = run_session(Command::parse_from(args).args).await;
            match case.as_str() {
                "inside" => result.unwrap(),
                "invalid" => assert!(result.unwrap_err().to_string().contains("invalid_context")),
                _ => assert!(result.unwrap_err().to_string().contains("not logged in")),
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("gateway");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        let path = dir.path().join("context");
        std::fs::write(
            &path,
            json!({"schema":1,"socket":socket,"capability":"a".repeat(64)}).to_string(),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let gateway = tokio::spawn(async move {
            let mut reader = BufReader::new(listener.accept().await.unwrap().0);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let frame: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(
                frame["action"]["arguments"],
                json!({"name":"sessions.create","input":{"body":{"provider":"codex","machine_id":"build"}}})
            );
            let operation = &frame["action"]["operation"];
            assert!(operation.is_string());
            reader
                .get_mut()
                .write_all(b"{\"schema\":1,\"state\":\"ok\",\"value\":{\"status\":\"pending\"}}\n")
                .await
                .unwrap();
            let mut reader = BufReader::new(listener.accept().await.unwrap().0);
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            let observe: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(observe["action"]["action"], "receipts.get");
            assert_eq!(observe["action"]["arguments"]["operation"], *operation);
            reader.get_mut().write_all(b"{\"schema\":1,\"state\":\"ok\",\"value\":{\"status\":\"accepted\",\"result\":{\"session_id\":\"child\"}}}\n").await.unwrap();
        });
        for case in ["outside", "inside", "invalid", "opt-out"] {
            let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
            child
                .args(["nested_new_routing", "--nocapture"])
                .env_clear()
                .env("MATRIX_AUTH_STATE_DIR", dir.path())
                .env("TEST_NEW_ROUTE", case);
            if case != "outside" {
                child.env(
                    "MATRIX_CALL_CONTEXT",
                    if case == "invalid" {
                        std::path::Path::new("relative")
                    } else {
                        &path
                    },
                );
            }
            assert!(child.status().await.unwrap().success(), "{case}");
        }
        gateway.await.unwrap();
        assert!(Command::try_parse_from(["session", "new", "--parent", "forged"]).is_err());
    }
}
