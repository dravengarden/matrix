use super::*;

struct FixtureHost;
impl Host for FixtureHost {
    fn call<'a>(
        &'a self,
        op: &'a str,
        _args: Value,
        _remaining: Duration,
    ) -> crate::BoxFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match op {
                "fixture.large" => Ok(json!("x".repeat(MAX_REPLY_BYTES))),
                "fixture.slow" => std::future::pending().await,
                _ => Ok(Value::Null),
            }
        })
    }

    fn finish(&self, _done: bool, frame: Value) -> Value {
        frame
    }

    fn call_error(&self, _op: &str, _echo: &str, code: String) -> Value {
        problem(&code, None)
    }
}

// Exercise the actual broker reply and the normal request framing without
// depending on the availability/timing of a contained workerd process.
async fn reply(op: &str, calls: usize, deadline: Duration) -> Value {
    let (mut client, server) = tokio::net::UnixStream::pair().unwrap();
    let body = json!({"op":op,"args":{}}).to_string();
    let nonce = "fixture";
    let req = format!(
        "POST /call HTTP/1.1\r\nContent-Length: {}\r\nx-blitz-nonce: {nonce}\r\n\r\n{body}",
        body.len()
    );
    let budget = ReplyBudget::new(MAX_BROKER_BYTES);
    let shutting_down = AtomicBool::new(false);
    let budget_exceeded = AtomicBool::new(false);
    let calls = AtomicUsize::new(calls);
    let cancel_flag = AtomicBool::new(false);
    let exchange = async {
        client.write_all(req.as_bytes()).await.unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).await.unwrap();
        let (_, body) = response.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap()
    };
    let (reply, ()) = tokio::join!(
        exchange,
        handle_broker_connection(
            server,
            nonce,
            &budget,
            &shutting_down,
            &budget_exceeded,
            &calls,
            &cancel_flag,
            Instant::now() + deadline,
            &FixtureHost,
        )
    );
    reply
}

#[tokio::test]
async fn blitz_broker_errors_explain_the_limit_and_recovery() {
    for (op, count, deadline, code, hints) in [
        (
            "fixture.read",
            MAX_CALLS,
            Duration::from_secs(2),
            "call_limit",
            &["16 SDK calls", "separate cowboy_read"][..],
        ),
        (
            "fixture.large",
            0,
            Duration::from_secs(2),
            "reply_too_large",
            &[
                "fixture.large",
                "256 KiB",
                "describe:true",
                "path",
                "limit/chars",
            ][..],
        ),
        (
            "fixture.slow",
            0,
            Duration::from_millis(100),
            "timeout",
            &["fixture.slow", "timeout_ms", "60000"][..],
        ),
    ] {
        let reply = reply(op, count, deadline).await;
        assert_eq!(reply["error"]["code"], code, "{reply}");
        let message = reply["error"]["message"].as_str().unwrap();
        for hint in hints {
            assert!(message.contains(hint), "{message}");
        }
    }
}
