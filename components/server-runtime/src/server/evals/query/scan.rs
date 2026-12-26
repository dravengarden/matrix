//! The rows that Vela aggregated for one request.

use std::collections::{BTreeMap, BTreeSet};

use futures::{StreamExt as _, stream::FuturesUnordered};
use matrix_evals_stats::ClusterKey;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::sql::{Branch, FIXED, MARKERS, kind};
use super::{Anchor, Bounds, Failure, POINT_LIMIT, Scan};
use crate::server::evals::vela::{Answer, ask};
use crate::store::eval_facts::Family;
use crate::vela::sql::Reader;

/// Of one statement. Vela allows 64 KiB.
const MAX_STATEMENT: usize = 48 * 1024;
/// Of one request, when Vela cannot answer for the whole window at once.
const MAX_STATEMENTS: usize = 64;
const MAX_ROWS: usize = 2_000_000;
/// The least time that is split again when an answer has too many rows.
const MIN_RANGE_MS: i64 = 60_000;
/// A failed statement costs as much as a good one, so not in halves.
const PARTS: i64 = 4;

pub(in crate::server::evals) struct Budget {
    deadline: Instant,
    points: usize,
    exhausted: BTreeSet<String>,
}

impl Budget {
    pub fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            points: 0,
            exhausted: BTreeSet::new(),
        }
    }

    // Keep the remaining query time unchanged while copying reduced groups.
    // The worker's own deadline continues to run, even on early returns.
    #[cfg(target_os = "linux")]
    pub fn snapshot<'a>(
        &'a mut self,
        observation: &'a mut Option<super::observation::Observation>,
    ) -> Option<(&'a mut super::observation::Observation, impl Drop + 'a)> {
        struct Pause<'a> {
            deadline: &'a mut Instant,
            start: Instant,
        }
        impl Drop for Pause<'_> {
            fn drop(&mut self) {
                *self.deadline += self.start.elapsed();
            }
        }
        Some((
            observation.as_mut()?,
            Pause {
                deadline: &mut self.deadline,
                start: Instant::now(),
            },
        ))
    }

    pub fn timed_out(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub fn charge(&mut self, points: usize) -> bool {
        if points > POINT_LIMIT.saturating_sub(self.points) || self.timed_out() {
            return false;
        }
        self.points += points;
        true
    }

    pub fn exhaust(&mut self, metric: &str) {
        self.exhausted.insert(metric.to_owned());
    }

    pub fn body(&self) -> Value {
        json!({"points": self.points, "exhausted": self.exhausted})
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Values {
    /// The count and the sum of each measure of the family.
    Sums(Vec<(u64, i64)>),
    /// The facts whose value of one measure has this number of bits.
    Histogram { measure: usize, bits: u32 },
}

#[derive(Debug, PartialEq)]
pub(super) struct Row {
    pub chunk: i64,
    pub bucket: i64,
    pub cluster: ClusterKey,
    pub mask: i64,
    pub stratum: Option<String>,
    pub facts: u64,
    pub values: Values,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Marker {
    at_ms: i64,
    component: String,
    change: String,
}

pub(in crate::server::evals) struct Data {
    pub(super) scan: Scan,
    rows: BTreeMap<Family, Vec<Row>>,
    excluded: Vec<(Family, i64, u64)>,
    pub(in crate::server::evals) capture: (i64, i64),
    markers: Vec<Marker>,
}

impl Data {
    /// Runs the statements of `scan`. When an answer would have too many rows,
    /// its time is split: all values are counts and sums, so parts add up.
    pub async fn read(
        scan: Scan,
        vela: &Reader,
        anchor: Option<&Anchor>,
        deadline: Instant,
    ) -> Result<Self, Failure> {
        let mut data = Self {
            rows: BTreeMap::new(),
            excluded: Vec::new(),
            capture: (0, 0),
            markers: Vec::new(),
            scan,
        };
        let Some(bounds) = data.scan.bounds() else {
            return Ok(data);
        };
        let mut branches = data.scan.branches(bounds)?;
        if let Some(anchor) = anchor {
            branches.insert(0, data.scan.anchor(anchor)?);
        }
        let mut running = FuturesUnordered::new();
        let run = |branches: Vec<Branch>, range: Bounds| async move {
            let names: BTreeSet<_> = branches.iter().map(|(name, _)| *name).collect();
            let text: Vec<_> = branches.into_iter().map(|(_, sql)| sql).collect();
            let answer = ask(vela, &text.join("\nUNION ALL\n"), deadline).await;
            (answer, names, range)
        };
        let (mut statements, mut rows, mut anchored) = (0, 0, anchor.is_none());
        for statement in pack(branches) {
            statements += 1;
            running.push(run(statement, bounds));
        }
        while let Some((answer, names, range)) = running.next().await {
            match answer? {
                Answer::Complete(all) => {
                    rows += all.len();
                    if rows > MAX_ROWS {
                        return Err(Failure::VELA_TOO_MUCH);
                    }
                    for row in &all {
                        anchored |= data.push(row).ok_or(Failure::VELA_UNAVAILABLE)?;
                    }
                }
                Answer::Truncated => {
                    let step = (range.to_ms - range.from_ms) / PARTS + 1;
                    if step < MIN_RANGE_MS {
                        return Err(Failure::VELA_TOO_MUCH);
                    }
                    for part in (0..PARTS).map(|at| {
                        let from = range.from_ms + at * step;
                        Bounds::new(from, (from + step).min(range.to_ms))
                    }) {
                        let mut branches = data.scan.branches(part)?;
                        branches.retain(|(name, _)| names.contains(name));
                        if let Some(anchor) = anchor
                            && part.from_ms == range.from_ms
                            && names.contains(&[kind::ANCHOR, 0, 0, 0])
                        {
                            branches.push(data.scan.anchor(anchor)?);
                        }
                        for statement in pack(branches) {
                            statements += 1;
                            running.push(run(statement, part));
                        }
                    }
                    if statements > MAX_STATEMENTS {
                        return Err(Failure::VELA_TOO_MUCH);
                    }
                }
            }
        }
        drop(running);
        if !anchored {
            tracing::warn!("Vela does not have an eval fact that was sent to it");
            return Err(Failure::VELA_INCOMPLETE);
        }
        for rows in data.rows.values_mut() {
            rows.sort_by_key(|row| row.bucket);
        }
        data.markers.sort_by(|a, b| b.cmp(a));
        data.markers.truncate(MARKERS);
        Ok(data)
    }

    /// Whether the row says that the anchor is there. `None` is a row that no
    /// statement here asks for.
    fn push(&mut self, row: &[Value]) -> Option<bool> {
        let int = |at: usize| row.get(at)?.as_i64();
        let text = |at: usize| row.get(at)?.as_str().map(str::to_owned);
        let (bucket, facts) = (int(3)?, u64::try_from(int(8)?).ok()?);
        match int(0)? {
            kind::ANCHOR => return Some(facts > 0),
            kind::EXCLUDED => self
                .excluded
                .push((Family::parse(&text(7)?)?, bucket, facts)),
            kind::CAPTURE => {
                self.capture.0 += int(FIXED).unwrap_or(0);
                self.capture.1 += int(FIXED + 1).unwrap_or(0);
            }
            kind::MARKER => {
                if let (Some(component), Some(change)) = (text(4), text(7)) {
                    self.markers.push(Marker {
                        at_ms: bucket,
                        component,
                        change,
                    });
                }
            }
            kind @ (kind::SUMS | kind::HISTOGRAM) => {
                let family = *Family::ALL.get(usize::try_from(int(1)?).ok()?)?;
                let values = if kind == kind::SUMS {
                    let mut all = Vec::new();
                    for [count, sum] in row.get(FIXED..)?.as_chunks().0 {
                        // Shorter families have no value in the last columns.
                        all.push((count.as_u64().unwrap_or(0), sum.as_i64().unwrap_or(0)));
                    }
                    Values::Sums(all)
                } else {
                    Values::Histogram {
                        bits: u32::try_from(int(FIXED)?).ok()?,
                        measure: usize::try_from(int(FIXED + 1)?).ok()?,
                    }
                };
                self.rows.entry(family).or_default().push(Row {
                    chunk: int(2)?,
                    bucket,
                    cluster: ClusterKey {
                        session_id: text(4)?,
                        session_created_at_ms: int(5)?,
                    },
                    mask: int(6)?,
                    stratum: text(7),
                    facts,
                    values,
                });
            }
            _ => return None,
        }
        Some(false)
    }

    pub(super) fn rows(&self, family: Family, bounds: Bounds) -> &[Row] {
        let Some(rows) = self.rows.get(&family) else {
            return &[];
        };
        let at = |ms| rows.partition_point(|row| row.bucket < ms);
        &rows[at(bounds.from_ms)..at(bounds.to_ms)]
    }

    /// Facts of these families that name no session.
    pub fn excluded(&self, families: &[Family], bounds: Bounds) -> u64 {
        self.excluded
            .iter()
            .filter(|(family, at, _)| {
                families.contains(family) && (bounds.from_ms..bounds.to_ms).contains(at)
            })
            .map(|(_, _, facts)| facts)
            .sum()
    }

    pub fn capture_drop_rate(&self) -> Option<f64> {
        let (emitted, dropped) = (self.capture.0 as f64, self.capture.1 as f64);
        (emitted + dropped > 0.0).then_some(dropped / (emitted + dropped))
    }

    /// The newest releases, the last one first.
    pub fn markers(&self) -> Vec<Value> {
        let all = self.markers.iter().map(
            |one| json!({"at_ms": one.at_ms, "component": one.component, "change": one.change}),
        );
        all.collect()
    }
}

/// As few statements as the limit on their length allows.
fn pack(branches: Vec<Branch>) -> Vec<Vec<Branch>> {
    let mut all: Vec<Vec<Branch>> = Vec::new();
    let mut length = 0;
    for branch in branches {
        length += branch.1.len();
        match all.last_mut() {
            Some(last) if length <= MAX_STATEMENT => last.push(branch),
            _ => {
                length = branch.1.len();
                all.push(vec![branch]);
            }
        }
    }
    all
}

pub(in crate::server::evals) fn partial(at: i64, step: i64, watermark: i64, now: i64) -> bool {
    let end = at.saturating_add(step);
    end > watermark || end > now
}
