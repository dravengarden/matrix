//! What a transcript says about the prompt of a notice.

use std::collections::HashMap;
use std::ops::{ControlFlow, Range};

use anyhow::{Context as _, Result};

use super::tables::echo_origin_compatible;
use super::{NoticeClaimRelease, NoticeEchoEvidence, is_completed_turn_stop_reason};
use crate::agent_model::NoticeKind;
use crate::store::Store;
use crate::store::transcript_steps::{Claim, PROMPT, TURN_END, event};
use crate::store::transcripts::{Find, Kind, Read, Row, Transcript, Within};

/// Which notices have arrived or may have, when the session has moved. The transaction that
/// needs to know cannot read its rows.
pub(super) type MovedEchoes = Option<HashMap<String, bool>>;

/// The echoes of `cmid` that this release can decode, oldest first. The
/// Controller's own dispatch is another proof that some kinds need, see
/// `kind_trusted_dispatch`.
async fn echoes(rows: &mut Transcript<'_>, cmid: &str) -> Result<Vec<Row>> {
    let Some(kind) = NoticeKind::from_cmid(cmid) else {
        return Ok(Vec::new());
    };
    let echoes = Find {
        kinds: &[PROMPT],
        cmid: Some(cmid),
        ..Find::default()
    };
    let ledger = rows.in_ledger();
    let mut found = Vec::new();
    for row in rows.read(&echoes).await? {
        match row {
            Read::Row(row) if echo_origin_compatible(kind, &row.payload["update"]) => {
                found.push(row);
            }
            Read::Undecodable { error, .. } if !ledger => return Err(error),
            Read::Row(_) | Read::Undecodable { .. } => {}
        }
    }
    Ok(found)
}

/// Whether the prompt has arrived, or may have: a row since its claim that this
/// release cannot decode may be its echo. Such a prompt is not sent again.
pub(super) async fn arrived(rows: &mut Transcript<'_>, cmid: &str, claim: &Claim) -> Result<bool> {
    Ok(!echoes(rows, cmid).await?.is_empty()
        || rows.unclear_echo(cmid, Some(claim)).await?.is_some())
}

/// `claim`: see [`arrived`]. Without it only a row that names the notice
/// makes an echo unclear.
pub(super) async fn outcome(
    rows: &mut Transcript<'_>,
    cmid: &str,
    claim: Option<&Claim>,
) -> Result<NoticeEchoEvidence> {
    let echoes = echoes(rows, cmid).await?;
    let Some(echo) = echoes.iter().find(|row| !row.steers()) else {
        let unclear = rows.unclear_echo(cmid, claim).await?.is_some();
        return Ok(if unclear {
            NoticeEchoEvidence::Unclear
        } else {
            NoticeEchoEvidence::Absent
        });
    };
    let end = turn_end(rows, cmid, echo.seq.saturating_add(1)..u64::MAX).await?;
    Ok(NoticeEchoEvidence::Echoed {
        echo_seq: echo.seq,
        turn_completed: match end {
            TurnEnd::Ended { completed } => Some(completed),
            TurnEnd::Open | TurnEnd::OtherPrompt | TurnEnd::Unclear => None,
        },
        superseded_by_user_turn: end == TurnEnd::OtherPrompt,
    })
}

impl Store {
    /// Whether the transcript shows a notice, also one that joined a running turn. None: it
    /// does not say so clearly. Something names the notice that this release cannot read,
    /// or the Controller has no record that it sent the notice itself.
    pub async fn shows_notice(&self, session: &str, cmid: &str) -> Result<Option<bool>> {
        let sent = self.sqlite().notice_dispatch_trusted(session, cmid).await?;
        let mut rows = self.transcript(session).await?;
        if !echoes(&mut rows, cmid).await?.is_empty() {
            return Ok(sent.then_some(true));
        }
        let unclear = rows.unclear_echo(cmid, None).await?.is_some();
        Ok((!unclear).then_some(false))
    }

    /// Whether this user message can be the echo of the notice, by its own origin.
    #[must_use]
    pub fn is_echo_of_notice(kind: NoticeKind, update: &serde_json::Value) -> bool {
        echo_origin_compatible(kind, update)
    }
}

/// What ends the turn of a notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TurnEnd {
    Open,
    Ended {
        completed: bool,
    },
    /// A prompt of the user.
    OtherPrompt,
    /// A row that this release cannot decode may have ended it.
    Unclear,
}

/// What ends the turn of a notice in `range`, which begins behind its echo. The
/// boundary is the one of `project_events_*`: a steer, the same notice again
/// and untagged rows right behind it do not end the turn.
pub(super) async fn turn_end(
    rows: &mut Transcript<'_>,
    cmid: &str,
    range: Range<u64>,
) -> Result<TurnEnd> {
    let after = range.start;
    let ledger = rows.in_ledger();
    let later = Find {
        range,
        kinds: if ledger {
            &[TURN_END, PROMPT, Kind::Unknown]
        } else {
            &[TURN_END, PROMPT]
        },
        ..Find::default()
    };
    let mut end = TurnEnd::Open;
    let mut failed = None;
    // An untagged prompt, and how many rows before it belong to the notice.
    let (mut untagged, mut own) = (Vec::new(), 0_u64);
    rows.each_read(later, |row| {
        let row = match row {
            Read::Row(row) if !ledger || event(&row).is_some() => row,
            Read::Undecodable { error, .. } if !ledger => {
                failed = Some(error);
                return ControlFlow::Break(());
            }
            Read::Row(_) | Read::Undecodable { .. } => {
                end = TurnEnd::Unclear;
                return ControlFlow::Break(());
            }
        };
        if row.text("/kind") == Some("turn_end") {
            let reason = row.text("/stop_reason");
            let completed = reason.is_some_and(is_completed_turn_stop_reason);
            end = TurnEnd::Ended { completed };
            return ControlFlow::Break(());
        }
        if row.steers() {
            return ControlFlow::Continue(());
        }
        match row.text("/cmid") {
            Some(other) if other != cmid => {
                end = TurnEnd::OtherPrompt;
                return ControlFlow::Break(());
            }
            Some(_) => {}
            None => untagged.push((row.seq, own)),
        }
        own += 1;
        ControlFlow::Continue(())
    })
    .await?;
    if let Some(error) = failed {
        return Err(error);
    }
    for (seq, own) in untagged {
        if rows.bounds(after..seq).await?.count != own {
            return Ok(TurnEnd::OtherPrompt);
        }
    }
    Ok(end)
}

/// Whether `range`, which begins behind the echo of a notice, holds only more
/// blocks of the same prompt.
pub(super) async fn only_the_notice(
    rows: &mut Transcript<'_>,
    cmid: &str,
    range: Range<u64>,
) -> Result<bool> {
    let prompts = Find {
        range: range.clone(),
        kinds: &[PROMPT],
        ..Find::default()
    };
    let (mut only, mut own) = (true, 0_u64);
    rows.each_read(prompts, |row| {
        only = matches!(&row, Read::Row(row)
            if !row.steers() && row.text("/cmid").is_none_or(|other| other == cmid));
        own += 1;
        if only {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    })
    .await?;
    Ok(only && rows.bounds(range).await?.count == own)
}

impl Store {
    /// The echoes that a release needs to know before its transaction.
    pub(super) async fn moved_echoes(
        &self,
        session: &str,
        releases: &[NoticeClaimRelease],
    ) -> Result<MovedEchoes> {
        if releases.is_empty() || !self.transcript_moved(session).await? {
            return Ok(None);
        }
        let mut rows = self.transcript(session).await?;
        let mut found = HashMap::new();
        for release in releases {
            let cmid = &release.completion_id;
            let at_ms = release.expected_stamp.unwrap_or(0);
            let claim = self.claim(session, cmid, at_ms).await?;
            found.insert(cmid.clone(), arrived(&mut rows, cmid, &claim).await?);
        }
        Ok(Some(found))
    }
}

/// Whether the notice has an echo, inside a transaction of the main Store.
pub(super) async fn echoed_within(
    rows: Within<'_>,
    moved: &MovedEchoes,
    cmid: &str,
) -> Result<bool> {
    match rows {
        Within::Here(mut rows) => arrived(&mut rows, cmid, &Claim::unknown()).await,
        Within::Moved => moved
            .as_ref()
            .and_then(|moved| moved.get(cmid).copied())
            .context("transcript_unavailable: the session moved just now"),
    }
}
