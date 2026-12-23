//! The text of the statements for Vela. Names come from the fact vocabulary,
//! and every other value goes through [`quote`].

use std::collections::BTreeSet;

use serde_json::Value;
use tokio::time::Instant;

use super::estimate::{Statistic, Term};
use super::{Bounds, Failure, Filters};
use crate::server::evals::{
    registry::RegistryMetric,
    vela::{Answer, ask},
};
use crate::store::eval_facts::{Family, metric_registry::vela_dimension};
use crate::vela::sql::{Reader, quote};

pub(super) const FACTS: &str = "service = 'matrix-evals' AND event_name = 'matrix.eval.fact'";
pub(super) const SESSION: &str = "attributes ->> 'session_id'";
pub(super) const CREATED: &str = "json_get_int(attributes, 'session_created_at_ms')";
const NO_TEXT: &str = "CAST(NULL AS VARCHAR)";
const NO_INT: &str = "CAST(NULL AS BIGINT)";
/// The number of bits of `v`, from its logarithm `e`. In floating point that can
/// be one too high just below a power of two.
pub(super) const BITS: &str =
    "CASE WHEN v = 0 THEN 0 WHEN v < (CAST(1 AS BIGINT) << e) THEN e ELSE e + 1 END";
pub(super) const EXPONENT: &str =
    "LEAST(CAST(FLOOR(LOG2(CAST(GREATEST(v, 1) AS DOUBLE))) AS BIGINT), 62)";
/// Columns before the pairs of count and sum of each measure.
pub(super) const FIXED: usize = 9;
/// Vela refuses a statement with too many operators.
const PREDICATES: usize = 16;
pub(super) const MARKERS: usize = 20;

pub(super) mod kind {
    pub const ANCHOR: i64 = 0;
    pub const SUMS: i64 = 1;
    pub const HISTOGRAM: i64 = 2;
    pub const EXCLUDED: i64 = 3;
    pub const CAPTURE: i64 = 4;
    pub const MARKER: i64 = 5;
}

/// The kind, family, chunk and measure of a SELECT, and its text.
pub(super) type Branch = ([i64; 4], String);

pub(super) fn one_of<'a>(
    column: &str,
    values: impl IntoIterator<Item = &'a str>,
) -> Result<String, Failure> {
    let values = values
        .into_iter()
        .map(quote)
        .collect::<Result<Vec<_>, _>>()?;
    if values.is_empty() {
        return Ok("FALSE".into());
    }
    Ok(format!("{column} IN ({})", values.join(", ")))
}

pub(super) fn text(family: Family, dimension: &str) -> Result<String, Failure> {
    let name = vela_dimension(family, dimension).ok_or("unknown eval dimension")?;
    Ok(format!("attributes ->> '{name}'"))
}

fn measure(family: Family, name: &str) -> Result<(&'static str, String), Failure> {
    let name = family
        .spec()
        .measures
        .iter()
        .find(|known| **known == name)
        .ok_or("unknown eval measure")?;
    Ok((name, format!("json_get_int(attributes, 'measure.{name}')")))
}

fn of_family(family: Family) -> String {
    format!("attributes ->> 'family' = '{}'", family.as_str())
}

/// The facts that a term counts: its conditions, and the population.
fn predicate(metric: &RegistryMetric, term: &Term) -> Result<(Family, String), Failure> {
    let family = Family::parse(&term.family).ok_or("unknown eval family")?;
    let mut all = vec![one_of(
        &text(family, "session_origin")?,
        metric.session_origins(&[]),
    )?];
    for (dimension, allowed) in &term.conditions {
        let allowed = allowed
            .iter()
            .map(|value| match value {
                Value::String(value) => Ok(value.as_str()),
                Value::Bool(true) => Ok("true"),
                Value::Bool(false) => Ok("false"),
                _ => Err(Failure::from("invalid value in eval metric")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        all.push(one_of(&text(family, dimension)?, allowed)?);
    }
    Ok((family, all.join(" AND ")))
}

/// What the rows of one family have: a bit for each predicate, and the counts
/// and sums of the measures.
#[derive(Default)]
pub(super) struct FamilyScan {
    predicates: Vec<String>,
    pub(super) measures: Vec<&'static str>,
    /// The measures with a histogram, and the predicates of its metrics.
    quantiles: Vec<(usize, BTreeSet<usize>)>,
}

impl FamilyScan {
    fn measure(&mut self, name: &'static str) -> usize {
        position(&mut self.measures, name)
    }
}

fn position<T: PartialEq>(all: &mut Vec<T>, one: T) -> usize {
    all.iter()
        .position(|known| *known == one)
        .unwrap_or_else(|| {
            all.push(one);
            all.len() - 1
        })
}

/// How to read a term of a metric from the rows of its family.
pub(super) struct BoundTerm {
    pub family: Family,
    pub chunk: i64,
    pub bit: i64,
    pub count: Option<Count>,
    pub sums: Vec<usize>,
}

#[derive(Clone, Copy)]
pub(super) enum Count {
    Facts,
    Measure(usize),
}

/// A part of the window that is cut into buckets of `step`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Segment {
    pub bounds: Bounds,
    pub step: i64,
}

/// A fact that Vela must have, because it was sent some time ago. An empty or
/// wrong store would otherwise answer that there is nothing.
#[derive(Clone, Debug)]
pub(in crate::server::evals) struct Anchor {
    pub fact_id: String,
    pub observed_at_ms: i64,
}

/// All that one request needs from Vela.
pub(in crate::server::evals) struct Scan {
    pub(super) segments: Vec<Segment>,
    filters: Vec<String>,
    pub(super) families: std::collections::BTreeMap<Family, FamilyScan>,
    stratum: Option<(String, Vec<String>)>,
    markers: Option<Bounds>,
    capture: Option<Bounds>,
}

impl Scan {
    pub fn new(filters: &Filters) -> Result<Self, Failure> {
        Ok(Self {
            segments: Vec::new(),
            filters: filters.sql()?,
            families: std::collections::BTreeMap::new(),
            stratum: None,
            markers: None,
            capture: None,
        })
    }

    /// Adds a window with buckets of `step` from its start. Windows can touch,
    /// but not overlap.
    pub fn window(&mut self, bounds: Bounds, step: i64) {
        if bounds.from_ms < bounds.to_ms {
            self.segments.push(Segment { bounds, step });
            self.segments.sort_by_key(|one| one.bounds.from_ms);
            debug_assert!(
                self.segments
                    .windows(2)
                    .all(|two| two[0].bounds.to_ms <= two[1].bounds.from_ms)
            );
        }
    }

    /// Adds windows that can overlap. Each part between two bounds is a bucket.
    pub fn windows(&mut self, windows: &[Bounds]) {
        let cuts: BTreeSet<_> = windows
            .iter()
            .flat_map(|one| [one.from_ms, one.to_ms])
            .collect();
        let cuts: Vec<_> = cuts.into_iter().collect();
        for two in cuts.windows(2) {
            let part = Bounds::new(two[0], two[1]);
            if windows
                .iter()
                .any(|one| one.from_ms <= part.from_ms && part.to_ms <= one.to_ms)
            {
                self.window(part, part.to_ms - part.from_ms);
            }
        }
    }

    /// Keeps the values of one dimension apart. With `only`, other values are
    /// left out.
    pub fn stratum(&mut self, dimension: &str, only: &[&str]) {
        let only = only.iter().map(|value| (*value).to_owned()).collect();
        self.stratum = Some((dimension.to_owned(), only));
    }

    pub fn markers(&mut self, bounds: Bounds) {
        self.markers = Some(bounds);
    }

    pub fn capture(&mut self, bounds: Bounds) {
        self.capture = Some(bounds);
    }

    pub fn metric(&mut self, metric: &RegistryMetric) -> Result<(), Failure> {
        let quantile = metric.declaration.statistic == Statistic::Quantile;
        let terms =
            std::iter::once(&metric.declaration.numerator).chain(&metric.declaration.denominator);
        for term in terms {
            let (family, predicate) = predicate(metric, term)?;
            let scan = self.families.entry(family).or_default();
            let index = position(&mut scan.predicates, predicate);
            let count = term.count.as_ref().filter(|name| *name != "$facts");
            for name in count.into_iter().chain(term.sum.iter().flatten()) {
                let measure = scan.measure(measure(family, name)?.0);
                if quantile {
                    let at = scan.quantiles.iter().position(|(one, _)| *one == measure);
                    let at = at.unwrap_or_else(|| {
                        scan.quantiles.push((measure, BTreeSet::new()));
                        scan.quantiles.len() - 1
                    });
                    scan.quantiles[at].1.insert(index);
                }
            }
        }
        Ok(())
    }

    pub(super) fn bind(&self, metric: &RegistryMetric, term: &Term) -> Option<BoundTerm> {
        let (family, predicate) = predicate(metric, term).ok()?;
        let scan = self.families.get(&family)?;
        let index = scan.predicates.iter().position(|one| *one == predicate)?;
        let measure = |name: &String| scan.measures.iter().position(|one| one == name);
        Some(BoundTerm {
            family,
            chunk: (index / PREDICATES) as i64,
            bit: 1 << (index % PREDICATES),
            count: match term.count.as_deref() {
                None => None,
                Some("$facts") => Some(Count::Facts),
                Some(_) => Some(Count::Measure(measure(term.count.as_ref()?)?)),
            },
            sums: term
                .sum
                .iter()
                .flatten()
                .map(measure)
                .collect::<Option<_>>()?,
        })
    }

    pub(super) fn bounds(&self) -> Option<Bounds> {
        let of = |bounds: Option<Bounds>| bounds.into_iter();
        let all: Vec<_> = self
            .segments
            .iter()
            .map(|one| one.bounds)
            .chain(of(self.markers))
            .chain(of(self.capture))
            .collect();
        Some(Bounds::new(
            all.iter().map(|one| one.from_ms).min()?,
            all.iter().map(|one| one.to_ms).max()?,
        ))
    }

    fn width(&self) -> usize {
        let measures = self.families.values().map(|scan| scan.measures.len());
        2 * measures.max().unwrap_or(0).max(1)
    }

    fn row(&self, columns: [&str; FIXED], values: &[String]) -> String {
        let mut all: Vec<_> = columns.iter().map(|one| (*one).to_owned()).collect();
        all.extend_from_slice(values);
        all.resize(FIXED + self.width(), NO_INT.to_owned());
        // DataFusion refuses two columns of the same name.
        let named = all.iter().enumerate();
        let named: Vec<_> = named.map(|(at, one)| format!("{one} AS c{at}")).collect();
        named.join(", ")
    }

    /// The condition for the time, and the bucket of a fact, inside `range`.
    fn time(&self, range: Bounds) -> Option<(String, String)> {
        let parts: Vec<_> = self
            .segments
            .iter()
            .filter_map(|one| Some((*one, within(one.bounds, range)?)))
            .collect();
        let (last, _) = parts.last()?;
        let bucket = |one: &Segment| {
            let (from, step) = (one.bounds.from_ms, one.step);
            if step >= one.bounds.to_ms - from {
                from.to_string()
            } else {
                format!("{from} + (ts_ms - {from}) / {step} * {step}")
            }
        };
        let mut cases = String::new();
        for (one, _) in &parts[..parts.len() - 1] {
            cases += &format!("WHEN ts_ms < {} THEN {} ", one.bounds.to_ms, bucket(one));
        }
        let bucket = if cases.is_empty() {
            format!("CAST({} AS BIGINT)", bucket(last))
        } else {
            format!("CAST(CASE {cases}ELSE {} END AS BIGINT)", bucket(last))
        };
        let mut joined: Vec<Bounds> = Vec::new();
        for (_, bounds) in parts {
            match joined.last_mut() {
                Some(last) if last.to_ms == bounds.from_ms => last.to_ms = bounds.to_ms,
                _ => joined.push(bounds),
            }
        }
        let mut condition = between(Bounds::new(joined.first()?.from_ms, joined.last()?.to_ms));
        if joined.len() > 1 {
            let any: Vec<_> = joined.into_iter().map(between).collect();
            condition += &format!(" AND ({})", any.join(" OR "));
        }
        Some((condition, bucket))
    }

    /// One SELECT for each kind of row, for the facts inside `range`. The name
    /// of a branch is the same for each range.
    pub(super) fn branches(&self, range: Bounds) -> Result<Vec<Branch>, Failure> {
        let mut all = Vec::new();
        if let Some((time, bucket)) = self.time(range) {
            for (family, scan) in &self.families {
                self.family(*family, scan, &time, &bucket, &mut all)?;
            }
            if !self.families.is_empty() {
                let sql = self.excluded(&time, &bucket)?;
                all.push(([kind::EXCLUDED, 0, 0, 0], sql));
            }
        }
        if let Some(bounds) = self.capture.and_then(|one| within(one, range)) {
            let sql = format!(
                "SELECT {} FROM logs WHERE {FACTS} AND {} AND {} AND attributes ->> 'dim.lane' = 'capture'",
                self.row(
                    [
                        "4", "0", "0", "0", NO_TEXT, NO_INT, "0", NO_TEXT, "COUNT(*)"
                    ],
                    &["emitted", "dropped"]
                        .map(|name| format!("SUM(json_get_int(attributes, 'measure.{name}'))")),
                ),
                between(bounds),
                of_family(Family::LaneHealth),
            );
            all.push(([kind::CAPTURE, 0, 0, 0], sql));
        }
        if let Some(bounds) = self.markers.and_then(|one| within(one, range)) {
            let sql = format!(
                "SELECT * FROM (SELECT {} FROM logs WHERE {FACTS} AND {} AND {} ORDER BY ts_ms DESC, vela_key DESC LIMIT {MARKERS})",
                self.row(
                    [
                        "5",
                        "0",
                        "0",
                        "ts_ms",
                        "attributes ->> 'dim.component'",
                        NO_INT,
                        "0",
                        "attributes ->> 'dim.change'",
                        "1",
                    ],
                    &[],
                ),
                between(bounds),
                of_family(Family::ReleaseMarker),
            );
            all.push(([kind::MARKER, 0, 0, 0], sql));
        }
        Ok(all)
    }

    fn family(
        &self,
        family: Family,
        scan: &FamilyScan,
        time: &str,
        bucket: &str,
        all: &mut Vec<Branch>,
    ) -> Result<(), Failure> {
        let mut conditions = vec![FACTS.to_owned(), time.to_owned(), of_family(family)];
        conditions.extend(self.filters.iter().cloned());
        let stratum = match &self.stratum {
            None => NO_TEXT.to_owned(),
            Some((dimension, only)) => {
                let column = text(family, dimension)?;
                if !only.is_empty() {
                    conditions.push(one_of(&column, only.iter().map(String::as_str))?);
                }
                column
            }
        };
        let conditions = conditions.join(" AND ");
        let index = family as i64;
        let columns = |mask: &str| {
            format!("{bucket} AS b, {SESSION} AS s, {CREATED} AS t, {mask} AS m, {stratum} AS x")
        };
        const KEPT: &str = "m > 0 AND s IS NOT NULL AND t IS NOT NULL";
        for (chunk, predicates) in scan.predicates.chunks(PREDICATES).enumerate() {
            let chunk_name = chunk.to_string();
            let mask = |wanted: &dyn Fn(usize) -> bool| {
                let bits: Vec<_> = predicates
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| wanted(chunk * PREDICATES + at))
                    .map(|(at, one)| format!("CASE WHEN {one} THEN {} ELSE 0 END", 1 << at))
                    .collect();
                (!bits.is_empty()).then(|| bits.join(" + "))
            };
            let Some(every) = mask(&|_| true) else {
                continue;
            };
            let mut values = Vec::new();
            let mut totals = Vec::new();
            for (at, name) in scan.measures.iter().enumerate() {
                values.push(format!(", {} AS v{at}", measure(family, name)?.1));
                totals.extend([format!("COUNT(v{at})"), format!("SUM(v{at})")]);
            }
            let sql = format!(
                "SELECT {} FROM (SELECT {}{} FROM logs WHERE {conditions}) WHERE {KEPT} GROUP BY b, s, t, m, x",
                self.row(
                    [
                        "1",
                        &index.to_string(),
                        &chunk_name,
                        "b",
                        "s",
                        "t",
                        "m",
                        "x",
                        "COUNT(*)"
                    ],
                    &totals,
                ),
                columns(&every),
                values.concat(),
            );
            all.push(([kind::SUMS, index, chunk as i64, 0], sql));
            for (at, users) in &scan.quantiles {
                let Some(mask) = mask(&|index| users.contains(&index)) else {
                    continue;
                };
                let value = measure(family, scan.measures[*at])?.1;
                let columns = columns(&mask);
                let sql = format!(
                    "SELECT {} FROM (SELECT b, s, t, m, x, {BITS} AS w FROM (SELECT *, {EXPONENT} AS e FROM (SELECT {columns}, ABS({value}) AS v FROM logs WHERE {conditions})) WHERE v IS NOT NULL) WHERE {KEPT} GROUP BY b, s, t, m, x, w",
                    self.row(
                        [
                            "2",
                            &index.to_string(),
                            &chunk_name,
                            "b",
                            "s",
                            "t",
                            "m",
                            "x",
                            "COUNT(*)"
                        ],
                        &["w".to_owned(), format!("CAST({at} AS BIGINT)")],
                    ),
                );
                all.push(([kind::HISTOGRAM, index, chunk as i64, *at as i64], sql));
            }
        }
        Ok(())
    }

    /// Facts that belong to no session, in any population.
    fn excluded(&self, time: &str, bucket: &str) -> Result<String, Failure> {
        let families = one_of(
            "attributes ->> 'family'",
            self.families.keys().map(|family| family.as_str()),
        )?;
        Ok(format!(
            "SELECT {} FROM (SELECT {bucket} AS b, attributes ->> 'family' AS x FROM logs WHERE {FACTS} AND {time} AND {families} AND ({SESSION} IS NULL OR {CREATED} IS NULL)) GROUP BY b, x",
            self.row(
                ["3", "0", "0", "b", NO_TEXT, NO_INT, "0", "x", "COUNT(*)"],
                &[],
            ),
        ))
    }

    pub(super) fn anchor(&self, anchor: &Anchor) -> Result<Branch, Failure> {
        let sql = format!(
            "SELECT {} FROM logs WHERE {}",
            self.row(
                [
                    "0", "0", "0", "0", NO_TEXT, NO_INT, "0", NO_TEXT, "COUNT(*)"
                ],
                &[],
            ),
            anchor.sql()?,
        );
        Ok(([kind::ANCHOR, 0, 0, 0], sql))
    }
}

impl Anchor {
    fn sql(&self) -> Result<String, Failure> {
        Ok(format!(
            "{FACTS} AND ts_ms = {} AND vela_key = {}",
            self.observed_at_ms,
            quote(&self.fact_id)?
        ))
    }

    /// Refuses a store that does not have the fact.
    pub(in crate::server::evals) async fn check(
        &self,
        vela: &Reader,
        deadline: Instant,
    ) -> Result<(), Failure> {
        let statement = format!("SELECT COUNT(*) AS n FROM logs WHERE {}", self.sql()?);
        match ask(vela, &statement, deadline).await? {
            Answer::Complete(rows) if rows.first().is_some_and(|row| row[0] != 0) => Ok(()),
            _ => {
                tracing::warn!("Vela does not have an eval fact that was sent to it");
                Err(Failure::VELA_INCOMPLETE)
            }
        }
    }
}

fn within(one: Bounds, range: Bounds) -> Option<Bounds> {
    let (from, to) = (one.from_ms.max(range.from_ms), one.to_ms.min(range.to_ms));
    (from < to).then(|| Bounds::new(from, to))
}

pub(super) fn between(bounds: Bounds) -> String {
    format!("ts_ms >= {} AND ts_ms < {}", bounds.from_ms, bounds.to_ms)
}

/// The sessions with facts that one side of a metric counts.
pub(in crate::server::evals) fn matching_sessions(
    metric: &RegistryMetric,
    term: &Term,
    filters: &Filters,
    stratum: Option<(&str, &str)>,
    bounds: Bounds,
) -> Result<String, Failure> {
    let (family, predicate) = predicate(metric, term)?;
    let mut all = vec![
        FACTS.to_owned(),
        between(bounds),
        of_family(family),
        predicate,
        format!("{SESSION} IS NOT NULL AND {CREATED} IS NOT NULL"),
    ];
    all.extend(filters.sql()?);
    if let Some((dimension, value)) = stratum {
        all.push(one_of(&text(family, dimension)?, [value])?);
    }
    let measured: Vec<_> = match term.count.as_deref() {
        Some("$facts") => Vec::new(),
        Some(name) => vec![measure(family, name)?.1],
        None => term
            .sum
            .iter()
            .flatten()
            .map(|name| Ok(measure(family, name)?.1))
            .collect::<Result<_, Failure>>()?,
    };
    if !measured.is_empty() {
        all.push(format!("COALESCE({}) IS NOT NULL", measured.join(", ")));
    }
    Ok(format!(
        "SELECT {SESSION} AS s, {CREATED} AS t, COUNT(*) AS n, MIN(ts_ms) AS a, MAX(ts_ms) AS z FROM logs WHERE {} GROUP BY s, t",
        all.join(" AND ")
    ))
}

#[cfg(test)]
#[path = "sql_tests.rs"]
mod tests;
