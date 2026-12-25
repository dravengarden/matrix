use super::{metrics, text, value_text};
use anyhow::{Result, ensure};
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value};
use sha2::{Digest as _, Sha256};

pub(crate) const BOUNDS: [f64; 21] = [
    0.005, 0.01, 0.016, 0.033, 0.05, 0.075, 0.1, 0.15, 0.2, 0.25, 0.3, 0.4, 0.5, 0.75, 1.0, 2.5,
    5.0, 10.0, 30.0, 60.0, 120.0,
];

/// One label set aggregates everything observed between two uploads. The
/// ceiling is the one of the cumulative counters below.
const MAX_POINT_COUNT: u64 = 1_000_000;

const COUNTERS: &[(&str, i64)] = &[
    ("sequence", 1_000_000),
    ("begun", 1_000_000),
    ("begun_before", 1_000_000),
    ("ended", 1_000_000),
    ("dropped_active", 1_000_000),
    ("dropped_active_before", 1_000_000),
    ("dropped_buffer", 1_000_000),
    ("dropped_buffer_before", 1_000_000),
    ("pending", 64),
    ("pending_before", 64),
];

const STALL_CONTEXT: &[(&str, &[&str])] = &[
    (
        "interaction",
        &[
            "typing",
            "ime",
            "scroll",
            "swipe",
            "session_switch",
            "ui_response",
            "idle",
        ],
    ),
    ("mounted", &["unknown", "0", "1-49", "50-199", "200+"]),
    ("ws_messages", &["0", "1-4", "5-19", "20+"]),
    ("react_commits", &["0", "1-4", "5-19", "20+"]),
    ("stream", &["active", "inactive"]),
    ("visibility", &["visible"]),
    ("detector", &["heartbeat", "frame_gap"]),
];

const UI_RESPONSE_CONTEXT: &[(&str, &[&str])] = &[
    ("kind", &["overlay", "view", "action"]),
    ("trigger", &["key", "pointer", "touch"]),
];

fn context_schema(
    instrument: &str,
    milestone: &str,
) -> &'static [(&'static str, &'static [&'static str])] {
    if instrument == "cowboy.client.performance.ui_response.duration" && milestone != "coverage" {
        UI_RESPONSE_CONTEXT
    } else if matches!(milestone, "context" | "observed") {
        STALL_CONTEXT
    } else {
        &[]
    }
}

fn integer(attrs: &[KeyValue], key: &str) -> Option<i64> {
    match attrs
        .iter()
        .find(|attribute| attribute.key == key)?
        .value
        .as_ref()?
        .value
    {
        Some(any_value::Value::IntValue(number)) => Some(number),
        _ => None,
    }
}

fn int_attribute(key: &str, value: i64) -> KeyValue {
    KeyValue {
        key: key.to_owned(),
        value: Some(AnyValue {
            value: Some(any_value::Value::IntValue(value)),
        }),
        ..Default::default()
    }
}

fn build(attrs: &[KeyValue]) -> &str {
    value_text(attrs, "build")
        .filter(|label| {
            label.strip_prefix("cowboy-v").is_some_and(|digits| {
                (1..=16).contains(&digits.len())
                    && digits.bytes().all(|character| character.is_ascii_digit())
            })
        })
        .unwrap_or("unknown")
}

pub(super) fn sanitize(
    point: &mut metrics::HistogramDataPoint,
    platform: &str,
    surface: &str,
    owner: &str,
    milestones: &[&str],
    instrument: &str,
) -> Result<()> {
    let attrs = &point.attributes;
    let mut result = vec![text("platform", platform), text("surface", surface)];
    let milestone = value_text(attrs, "milestone").unwrap_or("");
    let outcome = value_text(attrs, "outcome").unwrap_or("");
    ensure!(
        milestones.contains(&milestone) || (milestone == "coverage" && point.count == 0),
        "invalid frontend performance milestone"
    );
    ensure!(
        ["completed", "superseded", "failed", "cancelled", "timeout"].contains(&outcome),
        "invalid frontend performance outcome"
    );
    result.extend([text("milestone", milestone), text("outcome", outcome)]);
    // All delivery-aware operations (including main_thread_stall) keep the
    // same bounded histogram and private page/counter schema.
    if let Some(engine) = value_text(attrs, "engine") {
        ensure!(
            ["blink", "webkit", "gecko", "other"].contains(&engine),
            "invalid frontend performance engine"
        );
        ensure!(
            point.explicit_bounds == BOUNDS && point.count <= MAX_POINT_COUNT,
            "invalid frontend performance histogram"
        );
        let page = value_text(attrs, "page")
            .filter(|value| value.len() == 36)
            .and_then(|value| uuid::Uuid::try_parse(value).ok())
            .ok_or_else(|| anyhow::anyhow!("invalid frontend performance page"))?;
        let page_hash = format!("{:x}", Sha256::digest(format!("{owner}:{page}")));
        result.extend([
            text("engine", engine),
            text("build", build(attrs)),
            text("page", &page_hash[..32]),
        ]);
        for (key, ceiling) in COUNTERS {
            let value = integer(attrs, key)
                .filter(|number| (0..=*ceiling).contains(number))
                .ok_or_else(|| anyhow::anyhow!("invalid frontend performance counter"))?;
            result.push(int_attribute(key, value));
        }
        ensure!(
            integer(attrs, "sequence").is_some_and(|n| n > 0),
            "invalid frontend performance sequence"
        );
        for (value, previous) in [
            ("begun", "begun_before"),
            ("dropped_active", "dropped_active_before"),
            ("dropped_buffer", "dropped_buffer_before"),
        ] {
            ensure!(
                integer(attrs, value) >= integer(attrs, previous),
                "nonmonotonic frontend performance counter"
            );
        }
        let begun = integer(attrs, "begun").unwrap_or_default();
        let ended = integer(attrs, "ended").unwrap_or_default();
        ensure!(
            ended + integer(attrs, "dropped_active").unwrap_or_default() <= begun
                && integer(attrs, "dropped_buffer").unwrap_or_default() <= ended,
            "inconsistent frontend performance delivery counts"
        );
        ensure!(
            milestone != "end" || i64::try_from(point.count).is_ok_and(|count| count <= ended),
            "frontend performance ends exceed the ended counter"
        );
        if matches!(milestone, "context" | "observed") {
            ensure!(engine == "webkit", "invalid stall context engine");
        }
        for (key, allowed) in context_schema(instrument, milestone) {
            let label = value_text(attrs, key)
                .filter(|value| allowed.contains(value))
                .ok_or_else(|| anyhow::anyhow!("invalid stall context label"))?;
            result.push(text(key, label));
        }
        if instrument == super::SESSION_SWITCH_DURATION && milestone != "coverage" {
            let source = value_text(attrs, "source").unwrap_or("unknown");
            ensure!(
                ["memory", "replica", "network", "unknown"].contains(&source),
                "invalid frontend performance source"
            );
            result.push(text("source", source));
        }
    }
    point.attributes = result;
    Ok(())
}

pub(super) fn allows_population(point: &metrics::HistogramDataPoint, scope: &str) -> bool {
    let attrs = &point.attributes;
    let population = match (
        value_text(attrs, "surface"),
        value_text(attrs, "engine"),
        value_text(attrs, "platform"),
    ) {
        (Some("desktop"), Some("blink"), Some("web" | "macos")) => "desktop-blink",
        (Some("desktop"), Some("webkit"), Some("web" | "macos")) => "desktop-webkit",
        (Some("mobile" | "tablet"), Some("webkit"), Some("ios" | "web" | "macos")) => {
            "mobile-webkit"
        }
        _ => return false,
    };
    scope == "all" || scope == population
}

/// Local reader projection of the same closed wire registry.
pub(crate) mod evidence {
    use super::super::{
        MAIN_THREAD_STALL_DURATION, SESSION_SWITCH_DURATION, TRANSCRIPT_SCROLLBACK_DURATION,
        performance_milestones,
    };
    use super::BOUNDS;
    use serde::Serialize;
    use serde_json::Value;
    use std::collections::BTreeMap;
    const LEGACY_BOUNDS: &[f64] = &[
        0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1., 2.5, 5., 10., 30., 60., 120.,
    ];
    pub(crate) fn operation(instrument: &str) -> Option<&'static str> {
        Some(match instrument {
            SESSION_SWITCH_DURATION => "session.switch",
            "cowboy.client.performance.ui_response.duration" => "ui.response",
            TRANSCRIPT_SCROLLBACK_DURATION => "transcript.scrollback",
            "cowboy.client.performance.prompt_input.duration" => "prompt.input",
            "cowboy.client.performance.prompt_long_input.duration" => "prompt.long_input",
            "cowboy.client.performance.transcript_stream.duration" => "transcript.stream",
            MAIN_THREAD_STALL_DURATION => "main_thread_stall",
            _ => return None,
        })
    }

    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
    pub(crate) struct Labels {
        pub(crate) operation: &'static str,
        pub(crate) milestone: &'static str,
        pub(crate) platform: &'static str,
        pub(crate) surface: &'static str,
        pub(crate) engine: &'static str,
        pub(crate) build: String,
        pub(crate) source: &'static str,
        pub(crate) outcome: &'static str,
        #[serde(flatten)]
        pub(crate) context: BTreeMap<&'static str, &'static str>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub(crate) struct Population {
        platform: &'static str,
        surface: &'static str,
        engine: &'static str,
        build: String,
    }

    impl Labels {
        pub(crate) fn population(&self) -> Population {
            Population {
                platform: self.platform,
                surface: self.surface,
                engine: self.engine,
                build: self.build.clone(),
            }
        }

        pub(crate) fn build_rank(&self) -> u64 {
            self.build
                .strip_prefix("cowboy-v")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0)
        }
    }

    pub(crate) type Attributes = BTreeMap<String, Value>;
    fn dimension(attrs: &Attributes, key: &str, allowed: &[&'static str]) -> Option<&'static str> {
        let value = attrs.get(key)?.as_str()?;
        allowed.iter().copied().find(|label| *label == value)
    }

    fn build_label(attrs: &Attributes) -> String {
        attrs
            .get("build")
            .and_then(Value::as_str)
            .filter(|label| {
                label.strip_prefix("cowboy-v").is_some_and(|digits| {
                    (1..=16).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .unwrap_or("unknown")
            .into()
    }

    fn parse_labels(attrs: &Attributes, instrument: &str, op: &'static str) -> Option<Labels> {
        let milestones = performance_milestones(instrument)?;
        let milestone = dimension(attrs, "milestone", milestones)
            .or_else(|| dimension(attrs, "milestone", &["coverage"]))?;
        Some(Labels {
            operation: op,
            milestone,
            context: super::context_schema(instrument, milestone)
                .iter()
                .map(|(key, allowed)| Some((*key, dimension(attrs, key, allowed)?)))
                .collect::<Option<_>>()?,
            platform: dimension(attrs, "platform", &["web", "macos", "ios", "other"])?,
            surface: dimension(attrs, "surface", &["desktop", "tablet", "mobile", "other"])?,
            engine: dimension(attrs, "engine", &["blink", "webkit", "gecko", "other"])
                .unwrap_or("unknown"),
            build: build_label(attrs),
            source: dimension(
                attrs,
                "source",
                &["memory", "replica", "network", "unknown"],
            )
            .unwrap_or("unknown"),
            outcome: dimension(
                attrs,
                "outcome",
                &["completed", "failed", "superseded", "cancelled", "timeout"],
            )?,
        })
    }

    fn unsigned(value: &Value) -> Option<u64> {
        value.as_u64().or_else(|| {
            let digits = value.as_str()?;
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            digits.parse().ok()
        })
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Snapshot {
        sequence: u64,
        begun: u64,
        begun_before: u64,
        ended: u64,
        dropped_active: u64,
        dropped_active_before: u64,
        dropped_buffer: u64,
        dropped_buffer_before: u64,
        pending: u64,
        pending_before: u64,
    }

    #[derive(Clone, Debug)]
    pub(crate) struct Delivery {
        page: [u8; 16],
        snapshot: Snapshot,
    }

    fn read_delivery(attrs: &Attributes) -> Option<Delivery> {
        let page = attrs.get("page")?.as_str()?;
        if page.len() != 32
            || !page
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let mut hash = [0; 16];
        for (index, byte) in hash.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&page[index * 2..index * 2 + 2], 16).ok()?;
        }
        let counter = |key: &str| unsigned(attrs.get(key)?).filter(|value| *value <= 1_000_000);
        let snapshot = Snapshot {
            sequence: counter("sequence")?,
            begun: counter("begun")?,
            begun_before: counter("begun_before")?,
            ended: counter("ended")?,
            dropped_active: counter("dropped_active")?,
            dropped_active_before: counter("dropped_active_before")?,
            dropped_buffer: counter("dropped_buffer")?,
            dropped_buffer_before: counter("dropped_buffer_before")?,
            pending: counter("pending")?,
            pending_before: counter("pending_before")?,
        };
        (snapshot.sequence > 0
            && snapshot.begun >= snapshot.begun_before
            && snapshot.ended + snapshot.dropped_active <= snapshot.begun
            && snapshot.dropped_buffer <= snapshot.ended
            && snapshot.dropped_active >= snapshot.dropped_active_before
            && snapshot.dropped_buffer >= snapshot.dropped_buffer_before
            && snapshot.pending <= 64
            && snapshot.pending_before <= 64)
            .then_some(Delivery {
                page: hash,
                snapshot,
            })
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Histogram {
        pub(crate) modern: bool,
        pub(crate) buckets: Vec<u64>,
    }

    impl Histogram {
        fn bounds(&self) -> &'static [f64] {
            if self.modern { &BOUNDS } else { LEGACY_BOUNDS }
        }

        pub(crate) fn count(&self) -> u64 {
            self.buckets.iter().sum()
        }

        pub(crate) fn add(&mut self, other: &Self) -> bool {
            if self.modern != other.modern {
                return false;
            }
            for (bucket, count) in self.buckets.iter_mut().zip(&other.buckets) {
                *bucket += count;
            }
            true
        }

        pub(crate) fn percentile(&self, rank: u64) -> Option<f64> {
            let mut remaining = (self.count() * rank).div_ceil(100);
            if remaining == 0 {
                return None;
            }
            for (index, count) in self.buckets.iter().enumerate() {
                if *count >= remaining {
                    return self.bounds().get(index).map(|bound| bound * 1000.);
                }
                remaining -= count;
            }
            None
        }

        pub(crate) fn count_over(&self, edge_ms: f64) -> u64 {
            self.buckets
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    self.bounds()
                        .get(*index)
                        .is_none_or(|bound| bound * 1000. > edge_ms)
                })
                .map(|(_, count)| count)
                .sum()
        }
    }

    /// A compact per-hour sub-histogram contribution. Retain the observed clock
    /// and private delivery key: otherwise a retry across hours would inflate both
    /// the window totals and a rolling trend bucket crossing a UTC hour boundary.
    /// Never implement Serialize for the evidence or its delivery keys.
    #[derive(Clone, Debug)]
    pub(crate) struct Point {
        pub(crate) at: i64,
        pub(crate) labels: Labels,
        pub(crate) histogram: Histogram,
        pub(crate) delivery: Option<Delivery>,
    }

    fn parse_histogram(metric: &Value, instrument: &str, modern: bool) -> Option<Histogram> {
        let histogram = &metric["histogram"];
        if metric["name"] != instrument
            || metric["unit"] != "s"
            || histogram["aggregationTemporality"] != 1
        {
            return None;
        }
        let points = histogram["dataPoints"].as_array()?;
        if points.len() != 1 {
            return None;
        }
        let point = &points[0];
        let expected = if modern { &BOUNDS[..] } else { LEGACY_BOUNDS };
        let bounds = point["explicitBounds"].as_array()?;
        if bounds.len() != expected.len()
            || !bounds
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.as_f64() == Some(*expected))
        {
            return None;
        }
        let buckets: Vec<u64> = point["bucketCounts"]
            .as_array()?
            .iter()
            .map(|count| unsigned(count).filter(|value| *value <= 1_000_000_000))
            .collect::<Option<_>>()?;
        let count = unsigned(&point["count"]).filter(|value| *value <= 1_000_000_000)?;
        (buckets.len() == expected.len() + 1 && buckets.iter().sum::<u64>() == count)
            .then_some(Histogram { modern, buckets })
    }

    pub(crate) fn parse_point(
        at: i64,
        attrs: &Attributes,
        instrument: &str,
        op: &'static str,
        metric: &Value,
    ) -> std::result::Result<Point, &'static str> {
        let delivery = read_delivery(attrs);
        let histogram = parse_histogram(metric, instrument, delivery.is_some())
            .ok_or("incompatible_histogram")?;
        let labels = parse_labels(attrs, instrument, op).ok_or("incompatible_dimensions")?;
        Ok(Point {
            at,
            labels,
            histogram,
            delivery,
        })
    }

    #[derive(Debug)]
    struct Batch {
        snapshot: Snapshot,
        // All points of a sequence share one delivery snapshot. Point
        // identity is the complete admitted label tuple, including stall
        // context and UI response kind/trigger. Coalesced batches can have
        // several distinct contexts for the same phase, source and outcome.
        points: BTreeMap<Labels, Histogram>,
        received: u64,
    }

    #[derive(Default)]
    pub(crate) struct DeliveryCoverage {
        pages: BTreeMap<[u8; 16], BTreeMap<u64, Batch>>,
        invalid: bool,
    }

    #[derive(Clone, Debug, Default, Serialize)]
    pub(crate) struct CoverageCounts {
        observed_begun: u64,
        delivered_ends: u64,
        dropped_active: u64,
        dropped_buffer: u64,
        missing_samples: u64,
        pending_after: u64,
        sequence_gaps: u64,
    }

    impl CoverageCounts {
        pub(crate) fn ratio(&self) -> Option<f64> {
            (self.observed_begun != 0)
                .then_some(self.delivered_ends as f64 / self.observed_begun as f64)
        }
    }

    impl DeliveryCoverage {
        pub(crate) fn add(
            &mut self,
            delivery: &Delivery,
            labels: &Labels,
            histogram: &Histogram,
        ) -> bool {
            let sequences = self.pages.entry(delivery.page).or_default();
            let batch = sequences
                .entry(delivery.snapshot.sequence)
                .or_insert_with(|| Batch {
                    snapshot: delivery.snapshot.clone(),
                    points: BTreeMap::new(),
                    received: 0,
                });
            if batch.snapshot != delivery.snapshot {
                self.invalid = true;
                return false;
            }
            if let Some(previous) = batch.points.get(labels) {
                self.invalid |= previous != histogram;
                return false;
            }
            batch.points.insert(labels.clone(), histogram.clone());
            if labels.milestone == "end" {
                batch.received += histogram.count();
            }
            true
        }

        pub(crate) fn summarize(&self) -> Option<CoverageCounts> {
            if self.invalid || self.pages.is_empty() {
                return None;
            }
            let mut total = CoverageCounts::default();
            for sequences in self.pages.values() {
                let first = &sequences.first_key_value()?.1.snapshot;
                let last = &sequences.last_key_value()?.1.snapshot;
                let observed =
                    (last.begun + first.pending_before).checked_sub(first.begun_before)?;
                let delivered = sequences.values().map(|batch| batch.received).sum::<u64>();
                let active = last
                    .dropped_active
                    .checked_sub(first.dropped_active_before)?;
                let buffer = last
                    .dropped_buffer
                    .checked_sub(first.dropped_buffer_before)?;
                let missing = observed.checked_sub(delivered + active + buffer + last.pending)?;
                total.observed_begun += observed;
                total.delivered_ends += delivered;
                total.dropped_active += active;
                total.dropped_buffer += buffer;
                total.pending_after += last.pending;
                total.missing_samples += missing;
                total.sequence_gaps += last.sequence - first.sequence + 1 - sequences.len() as u64;
            }
            Some(total)
        }
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;

    fn aggregated_point(milestone: &str, count: u64, ended: i64) -> metrics::HistogramDataPoint {
        let mut attributes = vec![
            text("engine", "blink"),
            text("page", "b04e5a9b-27db-4b4b-b969-5fe9c33ca1f9"),
            text("milestone", milestone),
            text("outcome", "completed"),
        ];
        attributes.extend(COUNTERS.iter().map(|(key, _)| {
            int_attribute(
                key,
                match *key {
                    "sequence" => 1,
                    "begun" | "ended" => ended,
                    _ => 0,
                },
            )
        }));
        metrics::HistogramDataPoint {
            attributes,
            explicit_bounds: BOUNDS.to_vec(),
            count,
            ..Default::default()
        }
    }

    fn admits(instrument: &str, milestone: &str, count: u64, ended: i64) -> bool {
        sanitize(
            &mut aggregated_point(milestone, count, ended),
            "web",
            "desktop",
            "owner",
            super::super::performance_milestones(instrument).unwrap(),
            instrument,
        )
        .is_ok()
    }

    #[test]
    fn otlp_admits_aggregated_label_sets_up_to_the_counter_ceiling() {
        let stalls = super::super::MAIN_THREAD_STALL_DURATION;
        assert!(admits(stalls, "end", 700, 700));
        assert!(admits(stalls, "active", MAX_POINT_COUNT, 700));
        assert!(!admits(stalls, "active", MAX_POINT_COUNT + 1, 700));
        // An upload cannot deliver more ends than its page ever completed.
        assert!(!admits(stalls, "end", 701, 700));
    }

    #[test]
    fn otlp_admits_the_new_milestones_only_for_their_operation() {
        let switch = super::super::SESSION_SWITCH_DURATION;
        let long_input = "cowboy.client.performance.prompt_long_input.duration";
        assert!(admits(switch, "paint", 3, 3));
        for milestone in [
            "input_delay_blocked",
            "input_delay_unblocked",
            "handlers",
            "presentation",
        ] {
            assert!(admits(long_input, milestone, 3, 3));
            assert!(!admits(switch, milestone, 3, 3));
        }
        // The keydown count stands without any slow, completed operation.
        assert!(admits(long_input, "keydown", 250, 0));
        assert!(!admits(long_input, "paint", 3, 3));
    }

    #[test]
    fn scope_admits_only_its_closed_engine_and_surface_population() {
        for (surface, platform, engine, expected) in [
            ("desktop", "macos", "blink", "desktop-blink"),
            ("desktop", "macos", "webkit", "desktop-webkit"),
            ("mobile", "ios", "webkit", "mobile-webkit"),
            ("tablet", "ios", "webkit", "mobile-webkit"),
            ("desktop", "ios", "webkit", ""),
            ("mobile", "web", "blink", ""),
            ("desktop", "web", "gecko", ""),
        ] {
            let point = metrics::HistogramDataPoint {
                attributes: vec![
                    text("surface", surface),
                    text("platform", platform),
                    text("engine", engine),
                ],
                ..Default::default()
            };
            for scope in [
                "off",
                "desktop-blink",
                "desktop-webkit",
                "mobile-webkit",
                "all",
            ] {
                assert_eq!(
                    allows_population(&point, scope),
                    !expected.is_empty() && (scope == expected || scope == "all")
                );
            }
        }
    }
}
