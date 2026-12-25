//! Standard OTLP protobuf messages. No gRPC transport or external Collector.

#[cfg(feature = "full")]
use anyhow::{Result, ensure};
#[cfg(feature = "full")]
use opentelemetry_proto::tonic::{
    collector::{metrics::v1::ExportMetricsServiceRequest, trace::v1::ExportTraceServiceRequest},
    metrics::v1::metric,
};

pub use matrix_wire::otlp::*;

#[cfg(feature = "full")]
mod controller {
    use super::*;
    use crate::observability::{redact_message, sanitize_attributes};
    use opentelemetry_proto::tonic::{
        common::v1::{AnyValue, InstrumentationScope, KeyValue, any_value},
        metrics::v1::{self as metrics, number_data_point},
        resource::v1::Resource,
    };
    use sha2::{Digest as _, Sha256};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fmt::Write as _;

    mod frontend_performance;
    #[cfg(test)]
    pub(crate) use frontend_performance::BOUNDS as PERFORMANCE_TEST_BOUNDS;
    pub(crate) use frontend_performance::evidence as performance_evidence;

    pub fn now_nanos() -> u64 {
        chrono::Utc::now()
            .timestamp_nanos_opt()
            .and_then(|v| u64::try_from(v).ok())
            .unwrap_or(0)
    }

    pub fn text(key: &str, value: &str) -> KeyValue {
        KeyValue {
            key: key.into(),
            value: Some(AnyValue {
                value: Some(any_value::Value::StringValue(value.into())),
            }),
            ..Default::default()
        }
    }

    fn value_text<'a>(attrs: &'a [KeyValue], key: &str) -> Option<&'a str> {
        attrs
            .iter()
            .find(|a| a.key == key)
            .and_then(|a| a.value.as_ref())
            .and_then(|v| match &v.value {
                Some(any_value::Value::StringValue(s)) => Some(s.as_str()),
                _ => None,
            })
    }

    fn scope(value: &mut Option<InstrumentationScope>) {
        *value = Some(InstrumentationScope {
            name: "cowboy.web".into(),
            version: "1".into(),
            ..Default::default()
        });
    }

    fn resource(value: &mut Option<Resource>) -> (String, String) {
        let attrs = value.as_ref().map_or(&[][..], |r| r.attributes.as_slice());
        let platform = match value_text(attrs, "cowboy.platform") {
            Some("ios") => "ios",
            Some("macos") => "macos",
            Some("web") => "web",
            _ => "other",
        }
        .to_owned();
        let surface = match value_text(attrs, "cowboy.surface") {
            Some("mobile") => "mobile",
            Some("tablet") => "tablet",
            Some("desktop") => "desktop",
            _ => "other",
        }
        .to_owned();
        *value = Some(Resource {
            attributes: vec![
                text("service.name", "cowboy-web"),
                text("cowboy.platform", &platform),
                text("cowboy.surface", &surface),
            ],
            ..Default::default()
        });
        (platform, surface)
    }

    #[cfg(test)]
    pub(super) fn test_sanitize_attributes(attrs: &mut Vec<KeyValue>) {
        attributes(attrs);
    }

    fn attributes(attrs: &mut Vec<KeyValue>) {
        let input = serde_json::Value::Object(
            attrs
                .iter()
                .take(64)
                .filter_map(|a| {
                    let value = match a.value.as_ref()?.value.as_ref()? {
                        any_value::Value::StringValue(s) => serde_json::Value::String(s.clone()),
                        any_value::Value::BoolValue(v) => (*v).into(),
                        any_value::Value::IntValue(v) => (*v).into(),
                        any_value::Value::DoubleValue(v) if v.is_finite() => serde_json::json!(v),
                        _ => return None,
                    };
                    Some((a.key.clone(), value))
                })
                .collect(),
        );
        *attrs = sanitize_attributes(&input)
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| {
                let value = match value {
                    serde_json::Value::String(s) => any_value::Value::StringValue(s.clone()),
                    serde_json::Value::Bool(v) => any_value::Value::BoolValue(*v),
                    serde_json::Value::Number(v) if v.is_i64() => {
                        any_value::Value::IntValue(v.as_i64().unwrap())
                    }
                    _ => any_value::Value::DoubleValue(value.as_f64().unwrap_or(0.0)),
                };
                KeyValue {
                    key: key.clone(),
                    value: Some(AnyValue { value: Some(value) }),
                    ..Default::default()
                }
            })
            .collect();
    }

    fn ids(trace: &[u8], span: &[u8], required: bool) -> Result<()> {
        ensure!(
            (!required && trace.is_empty()) || (trace.len() == 16 && trace.iter().any(|b| *b != 0)),
            "invalid OTLP trace id"
        );
        ensure!(
            (!required && span.is_empty()) || (span.len() == 8 && span.iter().any(|b| *b != 0)),
            "invalid OTLP span id"
        );
        ensure!(
            span.is_empty() || !trace.is_empty(),
            "span id without trace id"
        );
        Ok(())
    }

    fn time(value: u64, now: u64) -> u64 {
        if value == 0 {
            now
        } else {
            value.clamp(
                now.saturating_sub(7 * 86_400_000_000_000),
                now.saturating_add(300_000_000_000),
            )
        }
    }

    fn finite_metric_attributes(attrs: &mut Vec<KeyValue>, platform: &str, surface: &str) {
        let mut result = vec![text("platform", platform), text("surface", surface)];
        for key in ["connection", "transport", "reason", "operation"] {
            if let Some(value) = value_text(attrs, key) {
                let allowed: &[&str] = match key {
                    "connection" => &["initial", "reconnect"],
                    "transport" => &["websocket", "http"],
                    "reason" => &[
                        "initial",
                        "close",
                        "error",
                        "online",
                        "visibility",
                        "timeout",
                        "heartbeat",
                        "other",
                    ],
                    _ => &[
                        "submit",
                        "prompt",
                        "open_session",
                        "cancel",
                        "set_config_option",
                        "sync",
                    ],
                };
                result.push(text(
                    key,
                    if allowed.contains(&value) {
                        value
                    } else {
                        "other"
                    },
                ));
            }
        }
        *attrs = result;
    }

    pub const SESSION_SWITCH_DURATION: &str = "cowboy.client.performance.session_switch.duration";
    pub const TRANSCRIPT_SCROLLBACK_DURATION: &str =
        "cowboy.client.performance.transcript_scrollback.duration";

    pub const MAIN_THREAD_STALL_DURATION: &str =
        "cowboy.client.performance.main_thread_stall.duration";

    pub(crate) const PROMPT_LONG_INPUT_DURATION: &str =
        "cowboy.client.performance.prompt_long_input.duration";

    pub(crate) fn performance_milestones(instrument: &str) -> Option<&'static [&'static str]> {
        match instrument {
            MAIN_THREAD_STALL_DURATION => Some(&["boot", "active", "context", "observed", "end"]),
            "cowboy.client.performance.ui_response.duration" => Some(&["paint", "ready", "end"]),
            SESSION_SWITCH_DURATION => Some(&["shell", "first_screen", "history", "paint", "end"]),
            TRANSCRIPT_SCROLLBACK_DURATION => Some(&["page", "mount_wait", "end"]),
            "cowboy.client.performance.prompt_input.duration" => {
                Some(&["typing_frame", "ime_frame", "end"])
            }
            PROMPT_LONG_INPUT_DURATION => Some(&[
                "event_timing",
                "input_delay",
                "input_delay_blocked",
                "input_delay_unblocked",
                "handlers",
                "presentation",
                "keydown",
                "end",
            ]),
            "cowboy.client.performance.transcript_stream.duration" => Some(&[
                "peak_long_animation_frame",
                "peak_attributed_script",
                "peak_webkit_frame_gap",
                "end",
            ]),
            _ => None,
        }
    }

    fn sanitize_histogram(
        point: &mut metrics::HistogramDataPoint,
        now: u64,
        platform: &str,
        surface: &str,
        owner: &str,
        instrument: &str,
    ) -> Result<()> {
        let performance = performance_milestones(instrument);
        if instrument == MAIN_THREAD_STALL_DURATION {
            ensure!(
                value_text(&point.attributes, "engine").is_some(),
                "stall instrument requires delivery schema"
            );
        }
        let valid_bounds =
            if performance.is_some() && value_text(&point.attributes, "engine").is_some() {
                point.explicit_bounds == frontend_performance::BOUNDS
                    && point.bucket_counts.len() == frontend_performance::BOUNDS.len() + 1
                    && point
                        .bucket_counts
                        .iter()
                        .try_fold(0u64, |count, bucket| count.checked_add(*bucket))
                        == Some(point.count)
            } else {
                crate::metrics_egress::valid_client_histogram(point)
            };
        ensure!(
            point.count <= 1_000_000_000 && valid_bounds,
            "invalid histogram bounds, buckets, or count"
        );
        ensure!(
            point
                .sum
                .is_some_and(|n| n.is_finite() && (0.0..=1e12).contains(&n)),
            "invalid histogram sum"
        );
        ensure!(
            [point.min, point.max]
                .into_iter()
                .flatten()
                .all(|n| n.is_finite() && (0.0..=1800.0).contains(&n)),
            "invalid histogram extrema"
        );
        ensure!(
            !matches!((point.min, point.max), (Some(min), Some(max)) if min > max),
            "reversed histogram extrema"
        );
        ensure!(
            point.time_unix_nano >= point.start_time_unix_nano,
            "invalid metric interval"
        );
        point.time_unix_nano = time(point.time_unix_nano, now);
        point.start_time_unix_nano =
            time(point.start_time_unix_nano, now).min(point.time_unix_nano);
        point.exemplars.clear();
        point.flags = 0;
        if let Some(milestones) = performance {
            frontend_performance::sanitize(
                point, platform, surface, owner, milestones, instrument,
            )?;
        } else {
            finite_metric_attributes(&mut point.attributes, platform, surface);
        }
        Ok(())
    }

    /// Closed instruments prevent unbounded state even for an authenticated client.
    fn instrument(metric: &metrics::Metric) -> Result<bool> {
        let counter = matches!(
            metric.name.as_str(),
            "cowboy.client.websocket.reconnects" | "cowboy.client.long_tasks"
        );
        let histogram = performance_milestones(&metric.name).is_some()
            || matches!(
                metric.name.as_str(),
                "cowboy.client.websocket.connect.duration"
                    | "cowboy.client.websocket.reconnect.duration"
                    | "cowboy.client.long_task.duration"
                    | "cowboy.client.navigation.duration"
                    | "cowboy.client.command.duration"
                    | "cowboy.client.first_output.duration"
            );
        ensure!(
            (counter && metric.unit == "{event}") || (histogram && metric.unit == "s"),
            "unknown OTLP instrument or unit"
        );
        Ok(counter)
    }

    /// Controller-only operations on the shared wire `Request`.
    pub trait RequestControllerExt {
        fn sanitize(&mut self, principal: &str) -> Result<()>;
        fn records(&self) -> String;
        fn local_only(&self) -> Result<bool>;
        fn allows_frontend_performance(&self, scope: &str) -> bool;
        fn legacy_browser_export(&self) -> Option<crate::otlp::Export>;
    }

    impl RequestControllerExt for Request {
        fn sanitize(&mut self, principal: &str) -> Result<()> {
            let now = now_nanos();
            let owner = format!("{:x}", Sha256::digest(principal.as_bytes()));
            let mut groups = 0;
            match self {
                Self::Logs(r) => {
                    ensure!(r.resource_logs.len() <= 4, "too many OTLP resources");
                    for r in &mut r.resource_logs {
                        resource(&mut r.resource);
                        r.schema_url.clear();
                        groups += r.scope_logs.len();
                        ensure!(groups <= 8, "too many OTLP scopes");
                        for s in &mut r.scope_logs {
                            scope(&mut s.scope);
                            s.schema_url.clear();
                            for log in &mut s.log_records {
                                ids(&log.trace_id, &log.span_id, false)?;
                                log.time_unix_nano = time(log.time_unix_nano, now);
                                log.observed_time_unix_nano = now;
                                log.flags &= 1;
                                log.severity_number = log.severity_number.clamp(0, 24);
                                log.severity_text = match log.severity_number {
                                    1..=4 => "TRACE",
                                    5..=8 => "DEBUG",
                                    9..=12 => "INFO",
                                    13..=16 => "WARN",
                                    17..=20 => "ERROR",
                                    21..=24 => "FATAL",
                                    _ => "",
                                }
                                .into();
                                sanitize_signal_log(log);
                                log.attributes.push(text("cowboy.owner", &owner));
                            }
                        }
                    }
                }
                Self::Traces(r) => {
                    ensure!(r.resource_spans.len() <= 4, "too many OTLP resources");
                    for r in &mut r.resource_spans {
                        resource(&mut r.resource);
                        r.schema_url.clear();
                        groups += r.scope_spans.len();
                        ensure!(groups <= 8, "too many OTLP scopes");
                        for s in &mut r.scope_spans {
                            scope(&mut s.scope);
                            s.schema_url.clear();
                            for span in &mut s.spans {
                                ids(&span.trace_id, &span.span_id, true)?;
                                ensure!(
                                    span.parent_span_id.is_empty()
                                        || (span.parent_span_id.len() == 8
                                            && span.parent_span_id.iter().any(|b| *b != 0)),
                                    "invalid parent span id"
                                );
                                ensure!(
                                    matches!(
                                        span.name.as_str(),
                                        "cowboy.client.connect"
                                            | "cowboy.client.command"
                                            | "cowboy.client.first_output"
                                    ),
                                    "unknown client span"
                                );
                                let start = span.start_time_unix_nano;
                                let end = span.end_time_unix_nano;
                                ensure!(
                                    start == 0
                                        || end == 0
                                        || end
                                            .checked_sub(start)
                                            .is_some_and(|duration| duration <= 1_800_000_000_000),
                                    "invalid span duration"
                                );
                                span.trace_state.clear();
                                span.flags &= 1;
                                span.kind = span.kind.clamp(0, 5);
                                if let Some(status) = &mut span.status {
                                    status.code = status.code.clamp(0, 2);
                                    status.message = redact_message(&status.message);
                                }
                                attributes(&mut span.attributes);
                                span.attributes.retain(|a| !reserved(&a.key));
                                span.attributes.push(text("cowboy.owner", &owner));
                                span.attributes.push(text("cowboy.trust", "client"));
                                span.events.truncate(8);
                                for event in &mut span.events {
                                    event.name = if valid_name(&event.name) {
                                        event.name.clone()
                                    } else {
                                        "client.event".into()
                                    };
                                    event.time_unix_nano = time(event.time_unix_nano, now);
                                    attributes(&mut event.attributes);
                                    event.attributes.retain(|a| !reserved(&a.key));
                                    event.attributes.truncate(4);
                                }
                                // Do not forward arbitrary remote links or baggage from a browser.
                                span.links.clear();
                            }
                        }
                    }
                }
                Self::Metrics(r) => {
                    ensure!(r.resource_metrics.len() <= 4, "too many OTLP resources");
                    for r in &mut r.resource_metrics {
                        let (platform, surface) = resource(&mut r.resource);
                        r.schema_url.clear();
                        groups += r.scope_metrics.len();
                        ensure!(groups <= 8, "too many OTLP scopes");
                        for s in &mut r.scope_metrics {
                            scope(&mut s.scope);
                            s.schema_url.clear();
                            ensure!(s.metrics.len() <= 32, "too many OTLP instruments");
                            for m in &mut s.metrics {
                                let counter = instrument(m)?;
                                m.description.clear();
                                m.metadata.clear();
                                match &mut m.data {
                                    Some(metric::Data::Sum(v)) if counter => {
                                        ensure!(
                                            v.aggregation_temporality == 1 && v.is_monotonic,
                                            "client counters must be monotonic delta"
                                        );
                                        for p in &mut v.data_points {
                                            let n = number(p)?;
                                            ensure!(
                                                (0.0..=1e9).contains(&n),
                                                "invalid counter value"
                                            );
                                            p.value = Some(number_data_point::Value::AsDouble(n));
                                            ensure!(
                                                p.time_unix_nano >= p.start_time_unix_nano,
                                                "invalid metric interval"
                                            );
                                            p.time_unix_nano = time(p.time_unix_nano, now);
                                            p.start_time_unix_nano =
                                                time(p.start_time_unix_nano, now)
                                                    .min(p.time_unix_nano);
                                            p.exemplars.clear();
                                            p.flags = 0;
                                            finite_metric_attributes(
                                                &mut p.attributes,
                                                &platform,
                                                &surface,
                                            );
                                        }
                                    }
                                    Some(metric::Data::Histogram(v)) if !counter => {
                                        ensure!(
                                            v.aggregation_temporality == 1,
                                            "client histograms must be delta"
                                        );
                                        for p in &mut v.data_points {
                                            sanitize_histogram(
                                                p, now, &platform, &surface, &owner, &m.name,
                                            )?;
                                        }
                                    }
                                    _ => anyhow::bail!("unsupported client metric aggregation"),
                                }
                            }
                        }
                    }
                }
            }
            Ok(())
        }

        /// The disposition is derived from the closed instrument registry.
        /// Reject mixed requests so a local instrument cannot ride an exportable batch.
        fn local_only(&self) -> Result<bool> {
            let Self::Metrics(request) = self else {
                return Ok(false);
            };
            let mut instruments = request
                .resource_metrics
                .iter()
                .flat_map(|resource| &resource.scope_metrics)
                .flat_map(|scope| &scope.metrics);
            let Some(first) = instruments.next() else {
                return Ok(false);
            };
            let local = performance_milestones(&first.name).is_some();
            ensure!(
                instruments.all(|metric| performance_milestones(&metric.name).is_some() == local),
                "local-only and exportable OTLP instruments must be submitted separately"
            );
            Ok(local)
        }

        fn allows_frontend_performance(&self, scope: &str) -> bool {
            let Self::Metrics(request) = self else {
                return false;
            };
            let mut metrics = request
                .resource_metrics
                .iter()
                .flat_map(|resource| &resource.scope_metrics)
                .flat_map(|scope| &scope.metrics);
            let Some(metric) = metrics.next() else {
                return false;
            };
            let Some(metric::Data::Histogram(histogram)) = &metric.data else {
                return false;
            };
            metrics.next().is_none()
                && !histogram.data_points.is_empty()
                && histogram
                    .data_points
                    .iter()
                    .all(|point| frontend_performance::allows_population(point, scope))
        }

        fn legacy_browser_export(&self) -> Option<crate::otlp::Export> {
            let Self::Traces(request) = self else {
                return Some(self.export());
            };
            let mut request = request.clone();
            let now = now_nanos();
            for scope in request
                .resource_spans
                .iter_mut()
                .flat_map(|resource| &mut resource.scope_spans)
            {
                scope.spans.retain_mut(|span| {
                    if !span
                        .end_time_unix_nano
                        .checked_sub(span.start_time_unix_nano)
                        .is_some_and(|duration| duration <= 1_800_000_000_000)
                    {
                        return false;
                    }
                    span.start_time_unix_nano = time(span.start_time_unix_nano, now);
                    span.end_time_unix_nano =
                        time(span.end_time_unix_nano, now).max(span.start_time_unix_nano);
                    true
                });
            }
            let request = Self::Traces(request);
            (request.count() > 0).then(|| request.export())
        }

        fn records(&self) -> String {
            let mut output = String::new();
            match self {
                Self::Logs(r) => {
                    for r in &r.resource_logs {
                        for s in &r.scope_logs {
                            for v in &s.log_records {
                                let _ = writeln!(
                                    output,
                                    "{}",
                                    serde_json::json!({"signal":"logs","resource":r.resource,"scope":s.scope,"record":v})
                                );
                            }
                        }
                    }
                }
                Self::Traces(r) => {
                    for r in &r.resource_spans {
                        for s in &r.scope_spans {
                            for v in &s.spans {
                                let _ = writeln!(
                                    output,
                                    "{}",
                                    serde_json::json!({"signal":"traces","resource":r.resource,"scope":s.scope,"span":v})
                                );
                            }
                        }
                    }
                }
                Self::Metrics(r) => {
                    for r in &r.resource_metrics {
                        for s in &r.scope_metrics {
                            for m in &s.metrics {
                                let points: Vec<serde_json::Value> = match &m.data {
                        Some(metric::Data::Sum(v)) => v.data_points.iter().map(|p| serde_json::json!({"sum":p,"aggregation_temporality":v.aggregation_temporality,"is_monotonic":v.is_monotonic})).collect(),
                        Some(metric::Data::Histogram(v)) => v.data_points.iter().map(|p| serde_json::json!({"histogram":p,"aggregation_temporality":v.aggregation_temporality})).collect(),
                        _ => Vec::new(),
                    };
                                for point in points {
                                    let _ = writeln!(
                                        output,
                                        "{}",
                                        serde_json::json!({"signal":"metrics","resource":r.resource,"scope":s.scope,"name":m.name,"unit":m.unit,"point":point})
                                    );
                                }
                            }
                        }
                    }
                }
            }
            output
        }
    }

    fn sanitize_signal_log(log: &mut opentelemetry_proto::tonic::logs::v1::LogRecord) {
        use signal_codes::{Level, SignalCode};
        let known = SignalCode::parse(&log.event_name).filter(|code| code.definition().otlp());
        let definition = known.unwrap_or(SignalCode::SignalsUnknownCode).definition();
        log.body = Some(AnyValue {
            value: Some(any_value::Value::StringValue(definition.description.into())),
        });
        if definition.code == SignalCode::SignalsUnknownCode {
            // Normalize both fresh unknown events and explicit envelopes BEFORE
            // general attribute truncation. Never preserve arbitrary content.
            let key = signal_codes::tracing_field("submitted_code")
                .expect("registered submitted_code projection");
            let attrs = &log.attributes[..log.attributes.len().min(64)];
            let submitted = signal_codes::bounded_submitted_code(if known.is_none() {
                &log.event_name
            } else {
                value_text(attrs, "submitted_code")
                    .or_else(|| value_text(attrs, key))
                    .unwrap_or("invalid_syntax")
            });
            log.event_name = definition.name.into();
            log.attributes.clear();
            log.attributes.push(text(key, &submitted));
            log.severity_number = 13;
            log.severity_text = "WARN".into();
            return;
        }
        if log.severity_number == 0 {
            let (number, label) = match definition.level {
                Level::Debug => (5, "DEBUG"),
                Level::Info => (9, "INFO"),
                Level::Warning => (13, "WARN"),
                Level::Error => (17, "ERROR"),
            };
            log.severity_number = number;
            log.severity_text = label.into();
        }
        attributes(&mut log.attributes);
        log.attributes.retain(|attr| {
            !reserved(&attr.key)
                && definition.field(&attr.key).is_some_and(|kind| {
                    use any_value::Value;
                    use signal_codes::FieldKind;
                    let value = attr.value.as_ref().and_then(|v| v.value.as_ref());
                    match kind {
                        FieldKind::Scalar => matches!(
                            value,
                            Some(
                                Value::StringValue(_)
                                    | Value::BoolValue(_)
                                    | Value::IntValue(_)
                                    | Value::DoubleValue(_)
                            )
                        ),
                        FieldKind::String => matches!(value, Some(Value::StringValue(_))),
                        FieldKind::Integer => matches!(value, Some(Value::IntValue(_))),
                        FieldKind::Number => {
                            matches!(value, Some(Value::IntValue(_) | Value::DoubleValue(_)))
                        }
                        FieldKind::Boolean => matches!(value, Some(Value::BoolValue(_))),
                    }
                })
        });
    }

    fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 128
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    }

    fn reserved(key: &str) -> bool {
        key.starts_with("cowboy.")
            || matches!(
                key,
                "service.name" | "session_id" | "machine_id" | "user_id" | "client_id"
            )
    }

    fn number(p: &metrics::NumberDataPoint) -> Result<f64> {
        match p.value {
            Some(number_data_point::Value::AsDouble(n)) if n.is_finite() => Ok(n),
            #[allow(clippy::cast_precision_loss)]
            Some(number_data_point::Value::AsInt(n)) => Ok(n as f64),
            _ => anyhow::bail!("invalid metric value"),
        }
    }

    /// One bounded Controller-owned writer, independent of browser resource IDs.
    #[derive(Default, Clone)]
    pub struct Aggregator {
        start: u64,
        streams: BTreeMap<String, metrics::Metric>,
    }

    impl Aggregator {
        pub fn aggregate(&mut self, request: &mut Request) -> Result<()> {
            let Request::Metrics(r) = request else {
                return Ok(());
            };
            // Commit all points together; a rejected request cannot half-increment counters.
            let mut candidate = self.clone();
            if candidate.start == 0 {
                candidate.start = now_nanos();
            }
            let now = now_nanos();
            let mut changed = BTreeSet::new();
            for m in r
                .resource_metrics
                .iter()
                .flat_map(|r| &r.scope_metrics)
                .flat_map(|s| &s.metrics)
            {
                let mut add = |attrs: &[KeyValue], data: metric::Data| -> Result<()> {
                    let key = format!("{}:{}", m.name, serde_json::to_string(attrs)?);
                    ensure!(
                        candidate.streams.contains_key(&key) || candidate.streams.len() < 512,
                        "metric stream limit"
                    );
                    let metric =
                        candidate
                            .streams
                            .entry(key.clone())
                            .or_insert_with(|| metrics::Metric {
                                name: m.name.clone(),
                                unit: m.unit.clone(),
                                ..Default::default()
                            });
                    match (&mut metric.data, data) {
                        (None, metric::Data::Sum(mut v)) => {
                            v.aggregation_temporality = 2;
                            v.data_points[0].start_time_unix_nano = candidate.start;
                            v.data_points[0].time_unix_nano = now;
                            metric.data = Some(metric::Data::Sum(v));
                        }
                        (None, metric::Data::Histogram(mut v)) => {
                            v.aggregation_temporality = 2;
                            v.data_points[0].start_time_unix_nano = candidate.start;
                            v.data_points[0].time_unix_nano = now;
                            metric.data = Some(metric::Data::Histogram(v));
                        }
                        (Some(metric::Data::Sum(old)), metric::Data::Sum(new)) => {
                            let n = number(&old.data_points[0])? + number(&new.data_points[0])?;
                            ensure!(n.is_finite(), "counter overflow");
                            old.data_points[0].value = Some(number_data_point::Value::AsDouble(n));
                            old.data_points[0].time_unix_nano = now;
                        }
                        (Some(metric::Data::Histogram(old)), metric::Data::Histogram(new)) => {
                            let a = &mut old.data_points[0];
                            let b = &new.data_points[0];
                            ensure!(
                                a.explicit_bounds == b.explicit_bounds,
                                "histogram boundary change"
                            );
                            a.count = a
                                .count
                                .checked_add(b.count)
                                .ok_or_else(|| anyhow::anyhow!("histogram count overflow"))?;
                            a.sum = Some(a.sum.unwrap_or(0.0) + b.sum.unwrap_or(0.0));
                            ensure!(a.sum.is_some_and(f64::is_finite), "histogram sum overflow");
                            for (a, b) in a.bucket_counts.iter_mut().zip(&b.bucket_counts) {
                                *a = a
                                    .checked_add(*b)
                                    .ok_or_else(|| anyhow::anyhow!("histogram bucket overflow"))?;
                            }
                            a.min = match (a.min, b.min) {
                                (Some(a), Some(b)) => Some(a.min(b)),
                                _ => None,
                            };
                            a.max = match (a.max, b.max) {
                                (Some(a), Some(b)) => Some(a.max(b)),
                                _ => None,
                            };
                            a.time_unix_nano = now;
                        }
                        _ => anyhow::bail!("metric type changed"),
                    }
                    changed.insert(key);
                    Ok(())
                };
                match &m.data {
                    Some(metric::Data::Sum(v)) => {
                        for p in &v.data_points {
                            add(
                                &p.attributes,
                                metric::Data::Sum(metrics::Sum {
                                    data_points: vec![p.clone()],
                                    ..v.clone()
                                }),
                            )?;
                        }
                    }
                    Some(metric::Data::Histogram(v)) => {
                        for p in &v.data_points {
                            add(
                                &p.attributes,
                                metric::Data::Histogram(metrics::Histogram {
                                    data_points: vec![p.clone()],
                                    ..v.clone()
                                }),
                            )?;
                        }
                    }
                    _ => anyhow::bail!("unsupported metric aggregation"),
                }
            }
            *r = ExportMetricsServiceRequest {
                resource_metrics: vec![metrics::ResourceMetrics {
                    resource: Some(Resource {
                        attributes: vec![text("service.name", "cowboy-client-aggregate")],
                        ..Default::default()
                    }),
                    scope_metrics: vec![metrics::ScopeMetrics {
                        scope: Some(InstrumentationScope {
                            name: "cowboy.client.aggregate".into(),
                            version: "1".into(),
                            ..Default::default()
                        }),
                        metrics: changed
                            .iter()
                            .filter_map(|k| candidate.streams.get(k).cloned())
                            .collect(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
            };
            *self = candidate;
            Ok(())
        }
    }
}

#[cfg(feature = "full")]
pub(crate) use controller::performance_evidence;
#[cfg(feature = "full")]
pub use controller::{
    Aggregator, MAIN_THREAD_STALL_DURATION, RequestControllerExt, SESSION_SWITCH_DURATION,
    TRANSCRIPT_SCROLLBACK_DURATION,
};
#[cfg(all(test, feature = "full"))]
pub(crate) use controller::{PERFORMANCE_TEST_BOUNDS, text as test_otlp_text};

#[cfg(feature = "full")]
pub(crate) fn stamp_local_runtime_trace(
    request: &mut Request,
    scope: &crate::trace_evidence::LocalTraceScope,
) {
    if let Request::Traces(request) = request
        && let Some(span) = request
            .resource_spans
            .first_mut()
            .and_then(|resource| resource.scope_spans.first_mut())
            .and_then(|scope| scope.spans.first_mut())
        && let Ok(binding) = serde_json::to_string(scope)
        && binding.len() <= 1024
    {
        span.attributes
            .push(controller::text(crate::logs::LOCAL_TRACE_SCOPE, &binding));
    }
}

#[cfg(feature = "full")]
pub fn runtime_span(owner: &str, record: &crate::runtime_trace::SpanRecord) -> Request {
    use opentelemetry_proto::tonic::{
        common::v1::{AnyValue, InstrumentationScope, KeyValue, any_value},
        resource::v1::Resource,
        trace::v1::{ResourceSpans, ScopeSpans, Span, Status},
    };
    let decode = |hex: &str| {
        hex.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    };
    let text = |key: &str, value: &str| KeyValue {
        key: key.into(),
        value: Some(AnyValue {
            value: Some(any_value::Value::StringValue(value.into())),
        }),
        ..Default::default()
    };
    Request::Traces(ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![text("service.name", record.stage.service())],
                ..Default::default()
            }),
            scope_spans: vec![ScopeSpans {
                scope: Some(InstrumentationScope {
                    name: "cowboy.runtime".into(),
                    version: "1".into(),
                    ..Default::default()
                }),
                spans: vec![Span {
                    trace_id: decode(record.context.trace_id()),
                    span_id: decode(record.context.span_id()),
                    parent_span_id: decode(&record.parent_span_id),
                    name: record.stage.name().into(),
                    kind: 1,
                    flags: 1,
                    start_time_unix_nano: record.started_ns,
                    end_time_unix_nano: record.started_ns + record.duration_ns,
                    attributes: vec![
                        text("cowboy.owner", owner),
                        text("cowboy.trust", "runtime"),
                        text(
                            "cowboy.outcome",
                            match record.outcome {
                                crate::runtime_trace::Outcome::Ok => "ok",
                                crate::runtime_trace::Outcome::Error => "error",
                                crate::runtime_trace::Outcome::Cancelled => "cancelled",
                            },
                        ),
                    ],
                    status: Some(Status {
                        code: if record.outcome == crate::runtime_trace::Outcome::Ok {
                            1
                        } else {
                            2
                        },
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
    })
}

#[cfg(all(any(test, feature = "test-support"), feature = "full"))]
pub fn client_fixtures() -> Vec<(Signal, Vec<u8>)> {
    use base64::Engine as _;
    let exports: Vec<Export> =
        serde_json::from_str(include_str!("../tests/fixtures/otel-client.json")).unwrap();
    exports
        .into_iter()
        .map(|v| {
            (
                v.signal,
                base64::engine::general_purpose::STANDARD
                    .decode(v.protobuf)
                    .unwrap(),
            )
        })
        .collect()
}

#[cfg(all(any(test, feature = "test-support"), feature = "full"))]
pub fn client_export_fixtures() -> Vec<(Signal, Vec<u8>)> {
    static FIXTURES: std::sync::OnceLock<Vec<(Signal, Vec<u8>)>> = std::sync::OnceLock::new();
    FIXTURES
        .get_or_init(|| {
            let mut aggregate = Aggregator::default();
            client_fixtures()
                .into_iter()
                .map(|(signal, bytes)| {
                    if signal != Signal::Metrics {
                        return (signal, bytes);
                    }
                    // Machine egress sees Controller-sanitized cumulative points.
                    let mut request = Request::decode(signal, &bytes).unwrap();
                    request.sanitize("fixture").unwrap();
                    aggregate.aggregate(&mut request).unwrap();
                    (signal, request.export().decode().unwrap().0)
                })
                .collect()
        })
        .clone()
}

#[cfg(all(test, feature = "full"))]
mod tests {
    use super::*;
    use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value};
    use opentelemetry_proto::tonic::metrics::v1::number_data_point;

    #[test]
    fn sanitization_preserves_scalar_types_and_full_integer_precision() {
        let expected = vec![
            ("integer_max", any_value::Value::IntValue(i64::MAX)),
            ("integer_min", any_value::Value::IntValue(i64::MIN)),
            ("double", any_value::Value::DoubleValue(1.5)),
            ("boolean", any_value::Value::BoolValue(true)),
        ];
        let mut attrs: Vec<KeyValue> = expected
            .iter()
            .map(|(key, value)| KeyValue {
                key: (*key).into(),
                value: Some(AnyValue {
                    value: Some(value.clone()),
                }),
                ..Default::default()
            })
            .collect();
        super::controller::test_sanitize_attributes(&mut attrs);
        for (key, value) in expected {
            assert_eq!(
                attrs.iter().find(|attr| attr.key == key).unwrap().value,
                Some(AnyValue { value: Some(value) })
            );
        }
    }

    #[test]
    fn browser_otlp_keeps_canonical_unknown_identity_and_default_severity() {
        let (signal, bytes) = client_fixtures()
            .into_iter()
            .find(|(signal, _)| matches!(signal, Signal::Logs))
            .unwrap();
        let request = Request::decode(signal, &bytes).unwrap();
        let Request::Logs(mut request) = request else {
            panic!("logs")
        };
        let log = &mut request.resource_logs[0].scope_logs[0].log_records[0];
        log.event_name = "future.browser.signal".into();
        log.severity_number = 0;
        let mut request = Request::Logs(request);
        request.sanitize("owner").unwrap();
        let Request::Logs(mut request) = request else {
            panic!("logs")
        };
        let log = &mut request.resource_logs[0].scope_logs[0].log_records[0];
        assert_eq!(log.event_name, "signals.unknown_code");
        assert_eq!(log.severity_number, 13);
        assert!(
            log.attributes
                .iter()
                .any(|a| a.key == "cowboy.signal.submitted_code"
                    && a.value.as_ref().and_then(|v| v.value.as_ref())
                        == Some(&any_value::Value::StringValue(
                            "future.browser.signal".into()
                        )))
        );

        log.event_name = "signals.unknown_code".into();
        log.attributes = vec![super::controller::text("submitted_code", "not a code")];
        log.severity_number = 0;
        let mut request = Request::Logs(request);
        request.sanitize("owner").unwrap();
        let Request::Logs(mut request) = request else {
            panic!("logs")
        };
        let log = &mut request.resource_logs[0].scope_logs[0].log_records[0];
        assert_eq!(log.severity_number, 13);
        assert!(
            log.attributes
                .iter()
                .any(|a| a.key == "cowboy.signal.submitted_code"
                    && a.value.as_ref().and_then(|v| v.value.as_ref())
                        == Some(&any_value::Value::StringValue("invalid_syntax".into())))
        );
        log.event_name = "client_read_failed".into();
        log.severity_number = 0;
        let mut request = Request::Logs(request);
        request.sanitize("owner").unwrap();
        let Request::Logs(mut request) = request else {
            panic!("logs")
        };
        let log = &mut request.resource_logs[0].scope_logs[0].log_records[0];
        assert_eq!(log.severity_number, 13);
        log.severity_number = 9;
        let mut request = Request::Logs(request);
        request.sanitize("owner").unwrap();
        let Request::Logs(request) = request else {
            panic!("logs")
        };
        assert_eq!(
            request.resource_logs[0].scope_logs[0].log_records[0].severity_number,
            9
        );
    }

    #[test]
    fn official_javascript_sdk_messages_decode_sanitize_and_aggregate() {
        let mut aggregator = Aggregator::default();
        let mut log_trace = Vec::new();
        let mut span_trace = Vec::new();
        for (signal, bytes) in client_fixtures() {
            let mut request = Request::decode(signal, &bytes).unwrap();
            assert_eq!(request.count(), 1);
            request.sanitize("test-user").unwrap();
            match &request {
                Request::Logs(r) => {
                    log_trace = r.resource_logs[0].scope_logs[0].log_records[0]
                        .trace_id
                        .clone()
                }
                Request::Traces(r) => {
                    span_trace = r.resource_spans[0].scope_spans[0].spans[0].trace_id.clone()
                }
                Request::Metrics(_) => aggregator.aggregate(&mut request).unwrap(),
            }
            let records = request.records();
            assert!(!records.contains("fixture-secret"));
            assert!(!records.contains("must-not-be-a-label"));
            assert!(!records.contains("test-user"));
            if signal == Signal::Metrics {
                assert!(records.contains("\"aggregation_temporality\":2"));
            }
        }
        assert_eq!(log_trace, span_trace);
        assert_eq!(log_trace.len(), 16);
    }

    #[test]
    fn delta_clients_share_one_cumulative_counter_and_invalid_batches_are_atomic() {
        let (signal, bytes) = client_fixtures().pop().unwrap();
        let mut aggregator = Aggregator::default();
        for (index, principal) in [
            "fixture-user-alpha",
            "fixture-user-beta",
            "fixture-user-alpha",
        ]
        .into_iter()
        .enumerate()
        {
            let mut request = Request::decode(signal, &bytes).unwrap();
            request.sanitize(principal).unwrap();
            aggregator.aggregate(&mut request).unwrap();
            let Request::Metrics(ref r) = request else {
                panic!("metrics")
            };
            let Some(metric::Data::Sum(sum)) =
                &r.resource_metrics[0].scope_metrics[0].metrics[0].data
            else {
                panic!("sum")
            };
            assert_eq!(sum.aggregation_temporality, 2);
            assert_eq!(
                sum.data_points[0].value,
                Some(number_data_point::Value::AsDouble(f64::from(
                    u32::try_from(index + 1).unwrap()
                )))
            );
            assert!(!request.records().contains(principal));
        }
        let mut bad = Request::decode(signal, &bytes).unwrap();
        let Request::Metrics(r) = &mut bad else {
            panic!("metrics")
        };
        let Some(metric::Data::Sum(sum)) =
            &mut r.resource_metrics[0].scope_metrics[0].metrics[0].data
        else {
            panic!("sum")
        };
        sum.aggregation_temporality = 2;
        assert!(bad.sanitize("client-a").is_err());
        sum_nan_rejected(signal, &bytes);
    }

    fn sum_nan_rejected(signal: Signal, bytes: &[u8]) {
        let mut bad = Request::decode(signal, bytes).unwrap();
        let Request::Metrics(r) = &mut bad else {
            panic!("metrics")
        };
        let Some(metric::Data::Sum(sum)) =
            &mut r.resource_metrics[0].scope_metrics[0].metrics[0].data
        else {
            panic!("sum")
        };
        sum.data_points[0].value = Some(number_data_point::Value::AsDouble(f64::NAN));
        assert!(bad.sanitize("client-a").is_err());
    }

    #[test]
    fn w3c_parent_creates_a_controller_child_without_trusting_browser_resources() {
        use crate::observability::Observability;
        use crate::runtime_trace::Outcome;

        let parent = "00-11111111111111111111111111111111-2222222222222222-01";
        let carrier = serde_json::json!({"traceparent": parent, "cowboy.owner": "forged"});
        let record = Observability::begin_command_trace(&carrier.to_string())
            .unwrap()
            .finish(Outcome::Ok)
            .unwrap();
        let request = runtime_span(&crate::trace_evidence::owner_hash("principal"), &record);
        assert!(!request.records().contains("forged"));
        assert!(!request.records().contains("principal"));
        let Request::Traces(r) = request else {
            panic!("trace")
        };
        let span = &r.resource_spans[0].scope_spans[0].spans[0];
        assert_eq!(span.trace_id, vec![0x11; 16]);
        assert_eq!(span.parent_span_id, vec![0x22; 8]);
        assert_ne!(span.span_id, span.parent_span_id);
        assert_eq!(span.name, "cowboy.controller.dispatch");
        for invalid in [
            "",
            "00-11111111111111111111111111111111-2222222222222222-00",
            "00-00000000000000000000000000000000-2222222222222222-01",
            "ff-11111111111111111111111111111111-2222222222222222-01",
            "00-11111111111111111111111111111111-2222222222222222-zz",
        ] {
            let carrier = serde_json::json!({"traceparent": invalid});
            assert!(Observability::begin_command_trace(&carrier.to_string()).is_none());
        }
        assert!(Request::decode(Signal::Logs, &[255]).is_err());
        assert!(Request::decode(Signal::Logs, &vec![0; MAX_BYTES + 1]).is_err());
    }
}
