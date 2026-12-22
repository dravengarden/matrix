//! What the rows before a turn's end say about that turn.

use anyhow::Result;

use super::super::classify_prompt_origin;
use crate::context_rollover::{AGENT_SWITCH_UPDATE, CLEAR_UPDATE, MARKER, resumes_native};
use crate::store::transcript_steps::{PROMPT, TURN_END};
use crate::store::transcripts::{Find, Kind, Order, Row, Transcript};

/// Which agent of the session wrote a row: the first sequence and the number of
/// each, in order.
pub(super) struct Segments(pub(super) Vec<(i64, i32)>);

impl Segments {
    fn agent(&self, seq: u64) -> i32 {
        let begun = |(start, _): &(i64, i32)| u64::try_from(*start).unwrap_or(0) <= seq;
        let index = self.0.partition_point(begun).checked_sub(1);
        index.map_or(1, |index| self.0[index].1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Window {
    /// The end of the turn before, unless the context began anew since.
    pub(super) previous: Option<(i64, i64)>,
    pub(super) agent_switched: bool,
    pub(super) renewed: bool,
    pub(super) compacted: bool,
    pub(super) prompt_origin: String,
    pub(super) idle_gap_ms: Option<i64>,
    pub(super) hibernated: bool,
    pub(super) restarted: bool,
}

impl Window {
    /// The window of the turn that ends at `end`.
    pub(super) async fn read(
        rows: &mut Transcript<'_>,
        segments: &Segments,
        end: u64,
    ) -> Result<Self> {
        let agent = segments.agent(end);
        let mut before = end;
        let previous = loop {
            let earlier = Find {
                range: 0..before,
                kinds: &[TURN_END],
                order: Order::Newest,
                limit: 32,
                ..Find::default()
            };
            let earlier = rows.outline(&earlier).await?;
            let own = earlier.iter().find(|row| segments.agent(row.seq) == agent);
            match (own, earlier.last()) {
                (Some(row), _) => break Some((row.seq, row.at_ms)),
                (None, Some(last)) => before = last.seq,
                (None, None) => break None,
            }
        };
        let since = Find {
            range: previous.map_or(0, |(seq, _)| seq + 1)..end,
            kinds: &[
                Kind::Event("lifecycle"),
                PROMPT,
                Kind::Update(CLEAR_UPDATE),
                Kind::Update(AGENT_SWITCH_UPDATE),
                Kind::Update(MARKER),
                Kind::Update("compaction_update"),
            ],
            ..Find::default()
        };
        let since = rows.find(&since).await?;
        Self::of(previous, &since, |seq| segments.agent(seq) == agent)
    }

    /// `rows` are those between the ends of both turns, of any agent. `own`
    /// tells which belong to the turn's agent.
    pub(super) fn of(
        previous: Option<(u64, i64)>,
        rows: &[Row],
        own: impl Fn(u64) -> bool,
    ) -> Result<Self> {
        let update = |row: &Row| row.text("/update/sessionUpdate").map(str::to_owned);
        let is = |row: &Row, name: &str| update(row).as_deref() == Some(name);
        let mut window = Self {
            previous: previous
                .map(|(seq, at_ms)| anyhow::Ok((i64::try_from(seq)?, at_ms)))
                .transpose()?,
            agent_switched: false,
            renewed: false,
            compacted: false,
            prompt_origin: "unknown".to_owned(),
            idle_gap_ms: None,
            hibernated: false,
            restarted: false,
        };
        // A clear begins the context anew for every agent.
        let mut start = 0;
        if let Some(clear) = rows.iter().rposition(|row| is(row, CLEAR_UPDATE)) {
            window.previous = None;
            start = clear + 1;
        }
        for (index, row) in rows.iter().enumerate().skip(start) {
            if own(row.seq) && is(row, AGENT_SWITCH_UPDATE) {
                window.agent_switched = resumes_native(&row.payload["update"]);
                if !window.agent_switched {
                    window.previous = None;
                    start = index + 1;
                }
            }
        }
        let mut prompted = false;
        for row in rows[start..].iter().filter(|row| own(row.seq)) {
            if row.text("/kind") == Some("lifecycle") {
                let status = row.text("/status");
                window.restarted |= matches!(status, Some("starting" | "exited"));
                window.hibernated |=
                    status == Some("exited") && row.text("/detail") == Some("hibernated");
            } else if is(row, MARKER) {
                window.renewed = true;
            } else if is(row, "compaction_update") {
                window.compacted |= row.text("/update/status") == Some("completed");
            } else if !prompted
                && is(row, "user_message_chunk")
                && row.text("/update/_meta/cowboyDelivery") != Some("current_turn")
            {
                prompted = true;
                window.prompt_origin = classify_prompt_origin(&row.payload);
                let gap = window.previous.map(|(_, end_ms)| row.at_ms - end_ms);
                window.idle_gap_ms = gap.filter(|gap| *gap >= 0);
            }
        }
        Ok(window)
    }
}
