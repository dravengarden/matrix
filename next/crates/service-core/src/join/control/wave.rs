//! Retire the original debts and owe one immutable message in the same
//! transaction. Even after restart, a queued or deferred notice never joins
//! another group. Inline answers retain their own acknowledgement path.
use super::*;

const HOLD_MS: u64 = 15 * 60 * 1000;
const MAX_CHARS: usize = 64_000;

struct Member {
    id: String,
    child: String,
    prompt: String,
    text: String,
    since: u64,
}

/// Notice grouping accepts reason suffixes and mixed case. Only a *closed*
/// example hides reports. Keep its tentative result until the matching fence
/// arrives so a broken fence cannot silence a request for help.
pub(super) fn urgent(text: &str) -> Option<&'static str> {
    let mut last = None;
    let mut fence = None;
    for line in text.lines().map(str::trim) {
        if let Some(marker) = line
            .as_bytes()
            .first()
            .filter(|&&b| matches!(b, b'`' | b'~'))
        {
            let width = line.bytes().take_while(|b| b == marker).count();
            if width >= 3 {
                let rest = &line[width..];
                if let Some((opening, before)) = fence {
                    if line.starts_with(opening) && rest.is_empty() {
                        last = before;
                        fence = None;
                    }
                } else if !rest.contains(&line[..width]) {
                    fence = Some((&line[..width], last));
                }
                continue;
            }
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if !key.eq_ignore_ascii_case("status") {
            continue;
        }
        let status = value
            .trim_start()
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or_default();
        if status.eq_ignore_ascii_case("blocked") {
            last = Some("STATUS: blocked");
        } else if status.eq_ignore_ascii_case("needs_context") {
            last = Some("STATUS: needs_context");
        } else if status.eq_ignore_ascii_case("done")
            || status.eq_ignore_ascii_case("done_with_concerns")
        {
            last = None;
        }
    }
    last
}

impl Member {
    fn may_wait(&self, now: u64) -> bool {
        if now.saturating_sub(self.since) >= HOLD_MS {
            return false;
        }
        // Only the service-authored header and footer are authoritative.
        // Old notices without the new footer go immediately. Never scan a
        // clipped quotation, even when recovering a persisted notice.
        let Some(header) = self.text.lines().next() else {
            return false;
        };
        let Some((_, result)) = header.rsplit_once(&format!(
            " finished the turn for your message {}: ",
            self.prompt
        )) else {
            return false;
        };
        let hint = read_hint(&self.child);
        self.text.ends_with(&hint)
            && ["EndTurn.", "end_turn."].iter().any(|reason| {
                result.strip_prefix(reason).is_some_and(|after| {
                    after == " Its last reply ends:" || after.trim_start() == hint
                })
            })
    }
}

impl Joined {
    pub(in crate::join) fn group_notices(
        &self,
        parent: &str,
        now: u64,
    ) -> Result<BTreeSet<String>> {
        let (open,members)=self.db.read_with(|tx|{
            let open:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM agent_watches WHERE caller=? AND state='open')",[parent],|r|r.get(0))?;
            let mut stmt=tx.prepare("SELECT call, child, prompt, notice_text, created_ms FROM agent_watches w
              WHERE caller=? AND notice='owed' AND call NOT LIKE '%-idle' AND call NOT LIKE 'wave-%'
              AND notice_text NOT LIKE '%This result may already have been returned inline to your call %'
              AND NOT EXISTS (SELECT 1 FROM service_ops o WHERE o.session=w.caller AND o.id='command:notice:'||w.call)
              AND NOT EXISTS (SELECT 1 FROM service_retired r WHERE r.session=w.caller AND r.item='command:notice:'||w.call)
              ORDER BY child,prompt LIMIT 256")?;
            let members=stmt.query_map([parent],|r|Ok(Member{id:r.get(0)?,child:r.get(1)?,prompt:r.get(2)?,text:r.get(3)?,since:r.get(4)?}))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((open,members))
        })?;
        let ids = || members.iter().map(|m| m.id.clone()).collect();
        if open
            && members.iter().all(|m| m.may_wait(now))
            && !self.reminded(parent, now, members.iter().map(|m| m.since).min())?
        {
            return Ok(ids());
        }
        if members.len() < 2 {
            return Ok(BTreeSet::new());
        }
        let first = &members[0];
        let text = combined(&members.iter().map(|m| m.text.as_str()).collect::<Vec<_>>());
        self.db.write_with(|tx|{
            for m in &members{
                ensure!(tx.execute("UPDATE agent_watches SET notice='dropped' WHERE caller=? AND call=? AND notice='owed' AND notice_text=?",
                    (parent,&m.id,&m.text))?==1,"notice changed");
            }
            tx.execute("INSERT INTO agent_watches(call,caller,child,prompt,created_ms,state,notice_text,notice)
             VALUES(?,?,?,?,?,'ended',?,'owed')",(format!("wave-{}",first.id),parent,&first.child,&first.prompt,now,&text))?;
            Ok(())
        })?;
        Ok(ids())
    }
}

// From components/server-runtime/src/server/notice_actor/wave.rs.
/// One text for several results, with a part of each.
#[must_use]
pub fn combined(texts: &[&str]) -> String {
    let mut text = format!("[Matrix] {} watched sessions finished:", texts.len());
    // Keep every member represented, even for a full 256-watch wave.
    let per_notice = MAX_CHARS.saturating_sub(text.chars().count()) / texts.len().max(1);
    for (index, individual) in texts.iter().enumerate() {
        let individual = individual
            .strip_prefix("[Matrix] ")
            .or_else(|| individual.strip_prefix("[Cowboy] "))
            .unwrap_or(individual);
        let prefix = format!("\n\n{}. ", index + 1);
        text.push_str(&prefix);
        let limit = per_notice.saturating_sub(prefix.chars().count());
        if individual.chars().count() <= limit {
            text.push_str(individual);
        } else {
            let lead = limit.saturating_sub(1) / 2;
            let tail = limit.saturating_sub(1 + lead);
            text.extend(individual.chars().take(lead));
            text.push('…');
            text.extend(
                individual
                    .chars()
                    .skip(individual.chars().count().saturating_sub(tail)),
            );
        }
    }
    text
}

#[test]
fn waiting_ends_on_timeout_or_a_question() {
    let member = |reason: &str, reply: &str| Member {
        id: "watch".into(),
        child: "n-b".into(),
        prompt: "p".into(),
        text: notice_text(
            "n-b",
            "",
            "p",
            &Outcome::Finished(reason.into(), tail(reply)),
        ),
        since: 100,
    };
    for earlier in ["```\nSTATUS: blocked\n```", "STATUS: needs_context"] {
        let reply = format!("{earlier}\n{}\nSTATUS: done", "x".repeat(2000));
        let excerpt = tail(&reply);
        assert!(excerpt.text.starts_with('…'));
        assert!(member("EndTurn", &excerpt.text).may_wait(100));
        assert!(member("EndTurn", &reply).may_wait(100));
    }
    let mut old = member("EndTurn", "STATUS: blocked");
    old.text = old
        .text
        .replace(" STATUS: blocked.", "")
        .replace("return await ", "");
    assert!(!old.may_wait(100));
    assert!(member("EndTurn", "").may_wait(100));
    let clean = member("EndTurn", "STATUS: done");
    assert!(clean.may_wait(100 + HOLD_MS - 1));
    assert!(!clean.may_wait(100 + HOLD_MS));
    assert!(!member("end_turn", "STATUS: blocked").may_wait(100));
    assert!(!member("end_turn", "STATUS: needs_context").may_wait(100));
    for status in ["blocked", "needs_context"] {
        let reply = format!(
            "STATUS: {status}\nQUESTION: help\nEVIDENCE: {}",
            "x".repeat(2000)
        );
        assert!(!member("EndTurn", &reply).may_wait(100));
    }
    assert!(!member("cancelled", "").may_wait(100));
}

#[cfg(test)]
fn waits_after_persisting(answer: &str) -> bool {
    let outcome = Outcome::Finished("EndTurn".into(), tail(answer));
    let text = notice_text("n-b", "", "p", &outcome);
    Member {
        id: "watch".into(),
        child: "n-b".into(),
        prompt: "p".into(),
        text,
        since: 100,
    }
    .may_wait(100)
}

#[test]
fn notice_status_accepts_reasons_case_and_unmatched_fences() {
    for line in [
        "STATUS: blocked - need the key",
        "STATUS: blocked.",
        "Status: blocked",
        "  StAtUs: NEEDS_CONTEXT: help",
        "```ls```\nSTATUS: blocked",
        "```rust\nSTATUS: blocked",
        "~~~\nStatus: needs_context",
    ] {
        assert!(!waits_after_persisting(line), "{line}");
    }
}

#[test]
fn notice_status_is_decided_before_clipping_a_fenced_quote() {
    for (quoted, actual, waits) in [("done", "blocked", false), ("blocked", "done", true)] {
        let answer = format!(
            "```text\n{}\nSTATUS: {quoted}\n```\nSTATUS: {actual}",
            "x".repeat(2000)
        );
        assert_eq!(waits_after_persisting(&answer), waits, "{actual}");
    }
}

#[test]
fn notice_status_ignores_closed_examples_and_superseded_reports() {
    for (answer, waits) in [
        ("Status: BLOCKED - help\nSTATUS: done.", true),
        ("STATUS: blocked\n~~~text\nSTATUS: done\n~~~", false),
        ("STATUS: done\n```\nSTATUS: blocked\n```", true),
        (
            "STATUS: blocked\nStatus: done_with_concerns - details",
            true,
        ),
        ("STATUS: done\nstatus: needs_context - why?", false),
        ("STATUS: blocked\nSTATUS: unknown", false),
        ("STATUS: blocked\nSTATUS: doneish", false),
        ("Status: blocked.\n```ls```\nSTATUS: done", true),
    ] {
        assert_eq!(waits_after_persisting(answer), waits, "{answer}");
    }
}
