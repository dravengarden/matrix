use super::super::super::accounts;
use super::*;

#[tokio::test]
#[ignore = "staged Pack"]
async fn project_call_with_two_machines() -> Result<()> {
    for separate in [false, true] {
        let root = tempfile::tempdir()?;
        let path = accounts::pair(root.path(), separate)?;
        let mut cfg: Value = serde_json::from_slice(&fs::read(&path)?)?;
        cfg["projects"] = json!([{"name":"demo","machine":"fixture","source_path":"/source"}]);
        if separate {
            cfg["projects"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"away","machine":"second","source_path":"/source"}));
        }
        cfg["agent_calls"] = json!({"mode":"reviews"});
        cfg["reviews"] = json!(true);
        for field in [
            "settings_agents",
            "settings_integration",
            "session_options",
            "review_routing",
        ] {
            cfg[field] = json!(true);
        }
        fs::write(&path, cfg.to_string())?;
        let host = Process::start(&path).await?;
        let (key, enc) = enroll(&host, root.path()).await?;
        let mut ws = online(&host, &key, &enc).await?;
        accounts::scoped(&host, UUID, &create("n-a")).await?;
        let id = request(&mut ws, "n-a").await?;
        reply(&mut ws, id, "/worktrees/n-a", true).await?;
        let g = grant(&mut ws).await?;
        let start = workers::next(&mut ws, "ensure_session").await?;
        workers::ready(&mut ws, &start, "w").await?;
        let headers = format!("Origin: https://{NAME}\r\nCookie: __Host-session=synthetic\r\n");
        let review = json!({"session":"n-a","operation":"review","request":{
            "provider":"auto","purpose":"review","title":"check","text":"notes",
            "base":"a".repeat(40),"commit":"b".repeat(40)}})
        .to_string();
        let submit = || host.request("/v1/reviews", Some(review.as_str()), &headers);
        let first = submit().await?;
        assert_eq!(first.0, if separate { 200 } else { 409 }, "{first:?}");
        if separate {
            assert_eq!(submit().await?, first);
        }
        let mut wrong = task();
        wrong["account"] = json!("other");
        let rejected = ask(&mut ws, &g, invoke("calls.start", wrong)).await?;
        assert_eq!(rejected["state"], "error", "{rejected}");
        let answer = ask(&mut ws, &g, invoke("calls.start", task())).await?;
        assert_eq!(
            answer["state"],
            if separate { "ok" } else { "error" },
            "{answer}"
        );
        if separate {
            let mut peer = accounts::second_line(&host, root.path()).await?;
            accounts::other(&host, json!({"tag":"open","number":1,"approval":"allowed"})).await?;
            accounts::adopt(&host, &mut peer, false).await?;
            let mut remote = invoke("calls.start", task());
            remote["operation"] = json!("remote");
            remote["arguments"]["text"] = json!("another project");
            remote["arguments"]["project"] = json!("away");
            let unnamed = ask(&mut ws, &g, remote.clone()).await?;
            assert_eq!(unnamed["state"], "error", "{unnamed}");
            remote["arguments"]["account"] = json!("other");
            remote["operation"] = json!("remote-explicit");
            let result = ask(&mut ws, &g, remote.clone()).await?;
            assert_eq!(result["state"], "ok", "{result}");
            assert_eq!(ask(&mut ws, &g, remote).await?, result);
            let child = result["value"]["child"].as_str().context("child")?;
            let checkout = request(&mut peer, child).await?;
            reply(&mut peer, checkout, &format!("/worktrees/{child}"), true).await?;
            let launched = workers::next(&mut peer, "ensure_session").await?;
            assert_eq!(launched["session"]["session_id"], child);
            assert_eq!(launched["session"]["provider_account_id"], accounts::SECOND);
        }
        host.stop().await?;
    }
    Ok(())
}
