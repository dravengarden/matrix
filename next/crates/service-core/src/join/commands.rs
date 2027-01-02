//! The commands a worker names by itself. A person sends one as an
//! ordinary prompt, so the service only keeps where the newest list stands.
use super::*;
use rusqlite::Transaction;

pub(super) const KIND: &str = "available_commands";

/// An older release leaves these frames unmarked. A worker reports its list
/// while it starts, so the first frames of the newest worker are enough. What
/// was looked at is remembered beside the scan for work, under a name of its
/// own, so a start does not read the beginning of every old session again.
pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    let fresh = format!(
        "WITH fresh AS MATERIALIZED (SELECT * FROM (
          SELECT n.session,n.epoch,coalesce(w.seq,0) AS seen,
           (SELECT max(seq) FROM service_frames f WHERE f.session=n.session AND f.epoch=n.epoch AND f.seq<=64) AS last
          FROM (SELECT session,epoch,max(ordinal) FROM transcript_streams GROUP BY session) n
          LEFT JOIN work_scan w ON w.session=n.session AND w.epoch='{KIND}/'||n.epoch) WHERE last>seen)"
    );
    tx.execute_batch(&format!(
        "{fresh} UPDATE service_frames SET kind='{KIND}' WHERE kind IS NULL AND (session,position) IN (
          SELECT f.session,f.position FROM fresh n
          CROSS JOIN service_frames f ON f.session=n.session AND f.epoch=n.epoch AND f.seq>n.seen AND f.seq<=n.last
          CROSS JOIN transcript_events e ON e.session=f.session AND e.epoch=f.epoch AND e.seq=f.seq
          WHERE CASE WHEN json_valid(e.frame) THEN json_extract(e.frame,'$.frame.event.update.sessionUpdate') END='available_commands_update');
         {fresh} INSERT OR REPLACE INTO work_scan SELECT session,'{KIND}/'||epoch,last FROM fresh;"
    ))?;
    Ok(())
}

/// The worker reads a prompt which starts with one of these as an order, for
/// example to sign out, or to sign in to a tool server. Its own reading:
/// spaces around the slash do not count, nor does the case.
fn is_command(text: &str, names: &[&str]) -> bool {
    let space = |c: char| c.is_whitespace() || c == '\u{feff}';
    let Some(command) = text.trim_start_matches(space).strip_prefix('/') else {
        return false;
    };
    let name = command.trim_start_matches(space).split(space).next();
    name.is_some_and(|name| names.contains(&name.to_lowercase().as_str()))
}

impl Joined {
    /// The position of the newest list, zero before the first one.
    pub(super) fn describe_commands(
        &self,
        tx: &Transaction<'_>,
        row: &mut Summary,
        reg: &Registration,
    ) -> Result<()> {
        if self.offers.commands
            && matches!(
                self.provider_kinds.get(&reg.digest),
                Some(ProviderKind::Codex | ProviderKind::Antigravity | ProviderKind::Claude)
            )
        {
            row.commands = Some(tx.kept_row(
                "SELECT coalesce(max(position),0) FROM service_frames WHERE session=? AND kind=?",
                (&row.session, KIND),
                |r| r.get(0),
            )?);
        }
        Ok(())
    }

    pub(super) fn check_text(&self, reg: &Registration, text: &str) -> Result<()> {
        ensure!(
            !match self.provider_kinds.get(&reg.digest) {
                Some(ProviderKind::Codex) => is_command(text, &["logout", "mcp"]),
                Some(ProviderKind::Claude) => is_command(text, &["login", "logout", "mcp"]),
                _ => false,
            },
            "not accepted: this command can change a sign-in"
        );
        Ok(())
    }

    /// The command would reach every model, also those that only a person
    /// chooses. A session sets the model of another one by its option.
    pub(super) fn check_agent_text(&self, reg: &Registration, text: &str) -> Result<()> {
        ensure!(
            self.provider_kinds.get(&reg.digest) != Some(&ProviderKind::Claude)
                || !is_command(text, &["model"]),
            "not accepted: only a person changes the model of Claude with a command"
        );
        Ok(())
    }

    /// Never says so about a command which an earlier release has stored.
    pub(super) fn check_command(
        &self,
        reg: &Registration,
        request: &Request,
        person: bool,
    ) -> Result<()> {
        let (Some((operation, session)), Some(text)) = (
            request.key(),
            match request {
                Request::Create(c) => c.first.as_deref(),
                Request::Prompt(c) => Some(c.text.as_str()),
                Request::Replace(c) => Some(c.text.as_str()),
                _ => None,
            },
        ) else {
            return Ok(());
        };
        if self.db.item(&key(session), &command(operation))?.is_some() {
            return Ok(());
        }
        if !person {
            self.check_agent_text(reg, text)?;
        }
        self.check_text(reg, text)
    }
}

#[test]
fn reads_a_command_like_the_worker() {
    for text in [
        "/logout",
        " \n/LogOut now",
        "/ logout",
        "\u{feff}/\u{a0}mcp\treconnect",
        "/mcp",
    ] {
        assert!(is_command(text, &["logout", "mcp"]), "{text:?}");
    }
    for text in [
        "logout",
        "/status",
        "/logouts",
        "/tmp/logout",
        "say /logout",
        "\u{2060}/logout",
        "/",
        "",
    ] {
        assert!(!is_command(text, &["logout", "mcp"]), "{text:?}");
    }
}

#[test]
fn a_start_reads_the_beginning_of_a_session_once() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let db = ledger::Journal::create(&tmp.path().join("ledger"), &tmp.path().join("witness"))?;
    Joined::install_events(&db)?;
    // What an older release leaves: frames without a mark.
    let add = |seq: u64| {
        let frame = serde_json::json!({"frame":{"event":{"event":"update","update":{"sessionUpdate":"available_commands_update"}}}});
        db.write_with(|tx| {
            tx.execute("INSERT INTO transcript_heads VALUES('n-a','w',0,?1,?1,0) ON CONFLICT DO UPDATE SET received=?1,observed=?1", [seq])?;
            tx.execute("INSERT OR IGNORE INTO transcript_streams(session,epoch) VALUES('n-a','w')", [])?;
            tx.execute("INSERT INTO transcript_events VALUES('n-a','w',?,?)", (seq, frame.to_string()))?;
            tx.execute("INSERT INTO service_frames VALUES('n-a',?1,'w',?1,0,NULL)", [seq])?;
            Ok(())
        })
    };
    let marked = || {
        db.read_with(|tx| {
            Ok(tx
                .prepare(
                    "SELECT seq FROM service_frames WHERE kind='available_commands' ORDER BY seq",
                )?
                .query_map([], |r| r.get::<_, u64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
    };
    add(1)?;
    add(2)?;
    Joined::install_events(&db)?;
    assert_eq!(marked()?, [1, 2]);
    // A frame that was looked at is not read again. A later one still is.
    db.write_with(|tx| Ok(tx.execute("UPDATE service_frames SET kind=NULL WHERE seq=1", [])?))?;
    add(3)?;
    add(65)?;
    Joined::install_events(&db)?;
    assert_eq!(marked()?, [2, 3]);
    Joined::install_events(&db)?;
    assert_eq!(marked()?, [2, 3]);
    Ok(())
}
