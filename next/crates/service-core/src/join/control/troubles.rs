//! What went wrong in the turns of a session, and when: turns that failed,
//! workers that stopped within one, and a prompt cache that was lost. The old
//! Matrix kept a log of its own for these. The ledger has all of it.
use super::*;

/// The newest turns of one session that are looked at.
const TURNS: usize = 200;
/// A cache that answered is expected to answer again within this time.
const WARM_MS: u64 = 30 * 60_000;
const SMALLEST: u64 = 8_000;
/// The longest reason that is shown.
const TEXT: usize = 4096;
const REFUSED: &str = "The model declined this request. Review its message before editing the request, changing models, or starting a new session. Queued messages require an explicit send.";

struct End {
    position: u64,
    at: u64,
    frame: String,
}

impl Joined {
    /// The troubles of one session of this person within a time, newest first.
    /// One ledger read of at most `TURNS` turns, each found by its key.
    pub fn troubles(&self, caller: &str, session: &str, from: u64, to: u64) -> Result<Vec<Value>> {
        let person = Principal::Person(self.person(caller)?);
        let (provider, ends) = self.db.read_with(|tx| {
            let Some(reg) =
                Self::registration_in(tx, session)?.filter(|r| r.owner.managed_by(&person))
            else {
                return Ok(Default::default());
            };
            Ok((reg.provider, ends(tx, session)?))
        })?;
        let mut rows = troubles(session, &ends);
        rows.retain(|row| {
            row["occurred_at_ms"]
                .as_u64()
                .is_some_and(|at| at > 0 && (from..=to).contains(&at))
        });
        for row in &mut rows {
            row["provider"] = json!(provider);
            row["agent"] = json!(provider);
        }
        Ok(rows)
    }
}

/// How the last turns ended, newest first.
fn ends(tx: &Transaction<'_>, session: &str) -> Result<Vec<End>> {
    let mut stmt = tx.prepare_cached(
        "SELECT f.position,f.changed,e.frame
         FROM (SELECT attempt FROM service_ops WHERE session=?1 AND attempt IS NOT NULL
           ORDER BY rowid DESC LIMIT ?2) o
         CROSS JOIN service_end n ON n.attempt=o.attempt AND n.session=?1
         CROSS JOIN service_frames f ON f.session=?1 AND f.epoch=n.worker AND f.seq=n.position
         CROSS JOIN transcript_events e ON e.session=?1 AND e.epoch=f.epoch AND e.seq=f.seq
         ORDER BY f.position DESC",
    )?;
    Ok(stmt
        .query_map((session, TURNS), |r| {
            Ok(End {
                position: r.get(0)?,
                at: r.get(1)?,
                frame: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn troubles(session: &str, ends: &[End]) -> Vec<Value> {
    let events: Vec<_> = ends
        .iter()
        .map(|end| {
            serde_json::from_str::<Value>(&end.frame)
                .map(|mut v| v["frame"]["event"].take())
                .unwrap_or_default()
        })
        .collect();
    let mut rows = Vec::new();
    for (n, (end, event)) in ends.iter().zip(&events).enumerate() {
        let row =
            |kind: &str, id: &str, severity: &str, state: &str, class: &str, summary: &str| {
                json!({"id":format!("{id}:{session}:{}",end.position),"occurred_at_ms":end.at,
                "kind":kind,"severity":severity,"state":state,"title":title(class),
                "summary":short(summary),"session_ref":session,"model":null,"classification":class})
            };
        let reason = event["stop_reason"].as_str();
        let refused = matches!(reason, Some("Refusal" | "refusal"));
        if let Some(error) = reason.and_then(|r| r.strip_prefix("error: ")) {
            let class = match classify(error) {
                "runtime_failure" => "session_command_error",
                class => class,
            };
            let severity = match class {
                "worker_startup_failure" | "process_exit" | "resource_exhaustion" => "critical",
                "provider_input_rejected" => "warning",
                _ => "error",
            };
            rows.push(row(
                "session_error",
                "runtime:turn-error",
                severity,
                "failed",
                class,
                error,
            ));
        } else if event["event"] != "turn_ended" || refused {
            // A later turn shows that the session works again.
            let state = if n == 0 { "active" } else { "recovered" };
            let detail = event["detail"].as_str().or(event["reason"].as_str());
            let (severity, class, text) = if refused {
                ("warning", "provider_refusal", REFUSED)
            } else if event["state"] == "crashed" {
                let text = detail.unwrap_or("Runtime crashed without a diagnostic detail");
                ("critical", classify(text), text)
            } else {
                let text = detail.unwrap_or("Runtime was interrupted");
                ("warning", "runtime_interruption", text)
            };
            rows.push(row(
                "session_error",
                "runtime:lifecycle",
                severity,
                state,
                class,
                text,
            ));
        }
        let before = ends.get(n + 1).zip(events.get(n + 1));
        if let Some((cold, warm)) =
            before.and_then(|(earlier, was)| lost((end.at, event), (earlier.at, was)))
        {
            let text = format!("Cache hit rate fell from {warm}% to {cold}% within 30 minutes");
            let class = "unexpected_active_cache_drop";
            rows.push(row(
                "cache_anomaly",
                "cache",
                "warning",
                "observed",
                class,
                &text,
            ));
        }
    }
    rows
}

/// The shares of two turns in a row, if a warm cache gave nothing to the later.
fn lost((at, now): (u64, &Value), (earlier, was): (u64, &Value)) -> Option<(u64, u64)> {
    let share = |event: &Value| {
        let input = event["usage"]["input_tokens"].as_u64()?;
        let cached = event["usage"]["cached_input_tokens"].as_u64()?;
        (input >= SMALLEST && cached <= input).then(|| cached.saturating_mul(100) / input)
    };
    let (now, was) = (share(now)?, share(was)?);
    (now < 10 && was >= 90 && earlier > 0 && at.checked_sub(earlier)? <= WARM_MS)
        .then_some((now, was))
}

fn title(class: &str) -> String {
    if class == "unexpected_active_cache_drop" {
        return "Unexplained active-session cache drop".into();
    }
    let text = class.replace('_', " ");
    let mut letters = text.chars();
    letters
        .next()
        .map(|first| first.to_ascii_uppercase().to_string() + letters.as_str())
        .unwrap_or_default()
}

fn short(text: &str) -> &str {
    &text[..text.floor_char_boundary(TEXT)]
}

/// The words of the old Matrix for the reasons that it knew.
fn classify(detail: &str) -> &'static str {
    let detail = detail.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| detail.contains(word));
    if detail.starts_with("antigravity_prompt_rejected:") {
        "provider_input_rejected"
    } else if detail.starts_with("antigravity_step_failed:") {
        "provider_step_failed"
    } else if has(&[
        "reload to retry restore",
        "did not complete acp session/resume",
        "did not complete acp session/load",
    ]) {
        "session_restore_timeout"
    } else if has(&["maximum context length", "prompt is too long"])
        || (has(&["context window"]) && has(&["exceed", "full", "limit reached"]))
    {
        "provider_context_limit"
    } else if has(&["stream ended without receiving any events"]) {
        "provider_empty_stream"
    } else if has(&["worker"])
        && has(&[
            "before readiness",
            "did not become ready",
            "generation launch failed",
            "spawning worker",
            "transient worker unit",
        ])
    {
        "worker_startup_failure"
    } else if has(&["oom", "out of memory", "signal: 9"]) {
        "resource_exhaustion"
    } else if has(&["protocol", "frame", "json-rpc"]) {
        "protocol_failure"
    } else if has(&[
        "connection",
        "disconnected",
        "network error",
        "socket",
        "timed out",
    ]) {
        "transport_failure"
    } else if has(&["exited", "exit status", "signal"]) {
        "process_exit"
    } else {
        "runtime_failure"
    }
}

#[test]
fn endings_become_the_rows_of_the_old_log() {
    let end = |position, event: Value| End {
        position,
        at: position * 1000,
        frame: json!({"frame":{"event":event}}).to_string(),
    };
    let used = |cached| json!({"input_tokens":10_000,"cached_input_tokens":cached});
    let ends = [
        end(
            5,
            json!({"event":"status","state":"crashed","detail":"process exited"}),
        ),
        end(4, json!({"event":"exited"})),
        end(
            3,
            json!({"event":"turn_ended","stop_reason":"error: context window is full"}),
        ),
        end(
            2,
            json!({"event":"turn_ended","stop_reason":"EndTurn","usage":used(100)}),
        ),
        end(
            1,
            json!({"event":"turn_ended","stop_reason":"EndTurn","usage":used(9500)}),
        ),
    ];
    let rows = troubles("n-a", &ends);
    let seen: Vec<_> = rows
        .iter()
        .map(|r| {
            let text = |key: &str| r[key].as_str().unwrap();
            (text("id"), text("state"), text("classification"))
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("runtime:lifecycle:n-a:5", "active", "process_exit"),
            (
                "runtime:lifecycle:n-a:4",
                "recovered",
                "runtime_interruption"
            ),
            (
                "runtime:turn-error:n-a:3",
                "failed",
                "provider_context_limit"
            ),
            ("cache:n-a:2", "observed", "unexpected_active_cache_drop"),
        ]
    );
    assert_eq!(
        rows[3]["summary"],
        "Cache hit rate fell from 95% to 1% within 30 minutes"
    );
}
