//! What a transcript says about the prompt of a notice.

use std::collections::HashMap;
use std::ops::ControlFlow;

use anyhow::{Context as _, Result};

use super::tables::echo_origin_compatible;
use super::{NoticeClaimRelease, NoticeEchoEvidence, is_completed_turn_stop_reason};
use crate::agent_model::NoticeKind;
use crate::store::Store;
use crate::store::transcript_steps::{PROMPT, TURN_END};
use crate::store::transcripts::{Find, Row, Transcript, Within};

/// Which notices have an echo, when the session has moved. The transaction that
/// needs to know cannot read its rows.
pub(super) type MovedEchoes = Option<HashMap<String, bool>>;

/// The echoes of `cmid`, oldest first. The Controller's own dispatch is another
/// proof that some kinds need, see `kind_trusted_dispatch`.
async fn echoes(rows: &mut Transcript<'_>, cmid: &str) -> Result<Vec<Row>> {
    let Some(kind) = NoticeKind::from_cmid(cmid) else {
        return Ok(Vec::new());
    };
    let echoes = Find {
        kinds: &[PROMPT],
        cmid: Some(cmid),
        ..Find::default()
    };
    let mut echoes = rows.find(&echoes).await?;
    echoes.retain(|row| echo_origin_compatible(kind, &row.payload["update"]));
    Ok(echoes)
}

pub(super) async fn echoed(rows: &mut Transcript<'_>, cmid: &str) -> Result<bool> {
    Ok(!echoes(rows, cmid).await?.is_empty())
}

/// The boundary of its turn is the one of `project_events_*`: a steer, the same
/// notice again and untagged rows right behind it do not end the turn.
pub(super) async fn outcome(rows: &mut Transcript<'_>, cmid: &str) -> Result<NoticeEchoEvidence> {
    let echoes = echoes(rows, cmid).await?;
    let Some(echo) = echoes.iter().find(|row| !row.steers()) else {
        return Ok(NoticeEchoEvidence::Absent);
    };
    let after = echo.seq.saturating_add(1);
    let later = Find {
        range: after..u64::MAX,
        kinds: &[TURN_END, PROMPT],
        ..Find::default()
    };
    // `Some(None)`: a prompt of the user.
    let mut end: Option<Option<bool>> = None;
    // An untagged prompt, and how many rows before it belong to the notice.
    let (mut untagged, mut own) = (Vec::new(), 0_u64);
    rows.each(later, |row| {
        if row.text("/kind") == Some("turn_end") {
            let reason = row.text("/stop_reason");
            end = Some(Some(reason.is_some_and(is_completed_turn_stop_reason)));
            return ControlFlow::Break(());
        }
        if row.steers() {
            return ControlFlow::Continue(());
        }
        match row.text("/cmid") {
            Some(other) if other != cmid => {
                end = Some(None);
                return ControlFlow::Break(());
            }
            Some(_) => {}
            None => untagged.push((row.seq, own)),
        }
        own += 1;
        ControlFlow::Continue(())
    })
    .await?;
    for (seq, own) in untagged {
        if rows.bounds(after..seq).await?.count != own {
            end = Some(None);
            break;
        }
    }
    Ok(NoticeEchoEvidence::Echoed {
        echo_seq: echo.seq,
        turn_completed: end.flatten(),
        superseded_by_user_turn: end == Some(None),
    })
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
            found.insert(cmid.clone(), echoed(&mut rows, cmid).await?);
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
        Within::Here(mut rows) => echoed(&mut rows, cmid).await,
        Within::Moved => moved
            .as_ref()
            .and_then(|moved| moved.get(cmid).copied())
            .context("transcript_unavailable: the session moved just now"),
    }
}
