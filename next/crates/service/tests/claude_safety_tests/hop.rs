//! The ordinary message on the way from the page to the program, with every
//! copy that a bad line can make of it. The page is the real one, the service
//! and its dispatcher are the installed ones, and the Machine is scripted.
use super::*;

/// The text that `claudeHop.ts` sends.
const TEXT: &str = "ordinary message";

impl Lab {
    fn copies_at_the_endpoint(&self) -> usize {
        let commands = self.peer.commands();
        let prompts = commands.iter().filter(|c| c["command"] == "prompt");
        prompts.filter(|c| c.to_string().contains(TEXT)).count()
    }
    async fn assert_one_entry(&self, stage: &str) -> Result<()> {
        let entries: Vec<String> = self.db.read_with(|tx| {
            let mut rows = tx.prepare(
                "SELECT input_id FROM deliveries
                WHERE recipient='session:n-a' AND input_id LIKE 'command:%' ORDER BY input_id",
            )?;
            let ids = rows.query_map([], |row| row.get(0))?;
            Ok(ids.collect::<Result<_, _>>()?)
        })?;
        // A copy under any other number would be one more line.
        assert_eq!(entries, ["command:one", "command:page"], "{stage}");
        let shown = history(&self.s).await?;
        let shown = shown["items"].as_array().unwrap();
        let shown = shown.iter().filter(|item| item["text"] == TEXT).count();
        assert_eq!(shown, 1, "messages shown {stage}");
        Ok(())
    }
    async fn assert_one(&self, stage: &str, at_the_endpoint: usize) -> Result<()> {
        self.assert_one_entry(stage).await?;
        assert_eq!(self.copies_at_the_endpoint(), at_the_endpoint, "{stage}");
        Ok(())
    }
    /// Two copies at once and a third after them. Each gets the old receipt.
    async fn late_copies(
        &self,
        relay: &Relay,
        body: &Value,
        stage: &str,
        at_the_endpoint: usize,
    ) -> Result<()> {
        let (one, two) = tokio::join!(self.person(body.clone()), self.person(body.clone()));
        let answers = [one, two, self.person(body.clone()).await];
        self.settle(relay, 1).await;
        self.assert_one(stage, at_the_endpoint).await?;
        for refusal in answers.into_iter().filter_map(Result::err) {
            // A copy that meets another one is told to ask again.
            assert_eq!(refusal.rule, "still in progress", "{stage}");
        }
        Ok(())
    }
    /// The first turn of the session is over and nothing waits.
    async fn ready(&self, relay: &Relay) -> Result<()> {
        self.person(create_split()).await.unwrap();
        self.settle(relay, 1).await;
        self.worker_up();
        self.settle(relay, 1).await;
        assert_eq!(self.sent(), ["ensure_session", "prompt"]);
        self.turn(1).await;
        Ok(())
    }
    /// The program takes the last prompt and answers it.
    async fn turn(&self, seq: u64) {
        let prompt = self.peer.commands().last().unwrap()["cmid"].clone();
        let id = prompt.as_str().unwrap();
        self.peer
            .deliver(&self.link, self.line, &started(seq, id), 6)
            .unwrap();
        self.work(300).await;
        self.finish(seq + 1, id).await;
    }
}

#[tokio::test]
#[ignore = "staged Pack"]
async fn page_retry_and_late_copies_reach_the_endpoint_once() -> Result<()> {
    let (lab, relay) = Lab::split().await?;
    lab.ready(&relay).await?;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let app = claude_safety_tests::signed_in(lab.root.path(), &lab.s)?;
    let http = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut page = tokio::process::Command::new("bun");
    page.arg("../../gui/fixture/claudeHop.ts")
        .arg(format!("http://{address}"))
        .kill_on_drop(true);
    // The dispatcher works while the copies arrive.
    let machines = async {
        for _ in 0..200 {
            lab.work(150).await;
            lab.worker_answers();
            code_answers(&relay, 1);
        }
    };
    let page = tokio::select! {
        output = page.output() => output?,
        () = machines => panic!("the page did not finish"),
    };
    http.abort();
    let _ = http.await;
    assert!(
        page.status.success(),
        "the page failed: {} {}",
        page.status,
        String::from_utf8_lossy(&page.stderr)
    );
    let body: Value = serde_json::from_slice(&page.stdout)?;
    assert_eq!(body["text"], TEXT);
    lab.settle(&relay, 1).await;
    lab.assert_one("after the retries of the page", 1).await?;
    lab.late_copies(&relay, &body, "before the turn", 1).await?;

    lab.turn(3).await;
    // The session is ready again, so a new message would be sent at once.
    assert_eq!(history(&lab.s).await?["summary"]["queued"], 0);
    lab.late_copies(&relay, &body, "after the turn", 1).await?;

    // The new line has its own record of what reached the endpoint.
    drop(relay);
    let (lab, relay) = lab.restart().await?.with_code_machine()?;
    lab.late_copies(&relay, &body, "after a restart", 0).await
}
