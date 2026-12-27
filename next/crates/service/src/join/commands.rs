//! The commands a Codex worker names by itself. A person sends one as an
//! ordinary prompt, so the service only keeps where the newest list stands.
use super::*;
use rusqlite::Transaction;

pub(super) const KIND: &str = "available_commands";

/// An older release leaves these frames unmarked. A worker reports its list
/// while it starts, so the first frames of the newest worker are enough.
pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "UPDATE service_frames AS f SET kind=?1 WHERE kind IS NULL AND seq<=64
 AND epoch=(SELECT epoch FROM transcript_streams s WHERE s.session=f.session ORDER BY ordinal DESC LIMIT 1)
 AND EXISTS(SELECT 1 FROM transcript_events e WHERE e.session=f.session AND e.epoch=f.epoch AND e.seq=f.seq
 AND json_valid(e.frame) AND json_extract(e.frame,'$.frame.event.update.sessionUpdate')='available_commands_update')",
        [KIND],
    )?;
    Ok(())
}

/// The worker reads a prompt which starts with one of these as an order to
/// sign out, or to sign in to a tool server. Its own reading: spaces around
/// the slash do not count, nor does the case.
fn changes_sign_in(text: &str) -> bool {
    let space = |c: char| c.is_whitespace() || c == '\u{feff}';
    let Some(command) = text.trim_start_matches(space).strip_prefix('/') else {
        return false;
    };
    let name = command.trim_start_matches(space).split(space).next();
    name.is_some_and(|name| ["logout", "mcp"].contains(&name.to_lowercase().as_str()))
}

impl Joined {
    fn has_commands(&self, reg: &Registration) -> bool {
        self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Codex)
    }

    /// The position of the newest list, zero before the first one.
    pub(super) fn describe_commands(
        &self,
        tx: &Transaction<'_>,
        row: &mut Summary,
        reg: &Registration,
    ) -> Result<()> {
        if self.offers.commands && self.has_commands(reg) {
            row.commands = Some(tx.query_row(
                "SELECT coalesce(max(position),0) FROM service_frames WHERE session=? AND kind=?",
                (&row.session, KIND),
                |r| r.get(0),
            )?);
        }
        Ok(())
    }

    pub(super) fn check_text(&self, reg: &Registration, text: &str) -> Result<()> {
        ensure!(
            !self.has_commands(reg) || !changes_sign_in(text),
            "not accepted: this command can change a sign-in"
        );
        Ok(())
    }

    /// Never says so about a command which an earlier release has stored.
    pub(super) fn check_command(&self, reg: &Registration, request: &Request) -> Result<()> {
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
        assert!(changes_sign_in(text), "{text:?}");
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
        assert!(!changes_sign_in(text), "{text:?}");
    }
}
