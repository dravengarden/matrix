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

pub(super) fn urgent(text: &str) -> Option<&'static str> {
    match goal::terminal_delegation_status(text) {
        Some("blocked") => Some("STATUS: blocked\n"),
        Some("needs_context") => Some("STATUS: needs_context\n"),
        _ => None,
    }
}

impl Member {
    fn may_wait(&self, now: u64) -> bool {
        if now.saturating_sub(self.since) >= HOLD_MS {
            return false;
        }
        let Some((_, result)) = self.text.split_once(&format!(
            " finished the turn for your message {}: ",
            self.prompt
        )) else {
            return false;
        };
        (result.starts_with("EndTurn.") || result.starts_with("end_turn."))
            && urgent(result).is_none()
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
        if open && members.iter().all(|m| m.may_wait(now)) {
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
            &Outcome::Finished(reason.into(), reply.into()),
        ),
        since: 100,
    };
    for earlier in ["```\nSTATUS: blocked\n```", "STATUS: needs_context"] {
        let reply = format!("{earlier}\n{}\nSTATUS: done", "x".repeat(2000));
        let excerpt = tail(&reply);
        assert!(excerpt.starts_with('…'), "{excerpt}");
        assert!(member("EndTurn", &excerpt).may_wait(100));
        assert!(member("EndTurn", &reply).may_wait(100));
    }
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
        assert!(!member("EndTurn", &tail(&reply)).may_wait(100));
    }
    assert!(!member("cancelled", "").may_wait(100));
}
