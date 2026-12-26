//! Optional, exact-generation telemetry Plugin activation. Public packages
//! carry no credentials; only Machine-private configuration selects egress.

#[cfg(all(test, feature = "full"))]
mod controller_tests;

use std::fs::OpenOptions;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSelection {
    pub plugin_id: String,
    pub plugin_version: String,
    pub generation_digest: String,
}

#[cfg(feature = "full")]
fn read_private<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    read_private_snapshot(path).map(|(value, _)| value)
}

// Local observation fences, not durable policy epochs. Holding the open file
// pins its inode so atomic replacement cannot recreate the same identity while
// a request retains this snapshot. No bytes, paths or digests enter a receipt.
#[cfg_attr(not(feature = "machine-host"), allow(dead_code))] // Controller only consumes the parsed startup selection.
struct PrivateSnapshot {
    file: std::fs::File,
    digest: [u8; 32],
    changed: (i64, i64),
}

impl PrivateSnapshot {
    fn matches(&self, current: &Self) -> bool {
        let Ok(original) = self.file.metadata() else {
            return false;
        };
        let Ok(observed) = current.file.metadata() else {
            return false;
        };
        original.dev() == observed.dev()
            && original.ino() == observed.ino()
            && self.digest == current.digest
            && self.changed == current.changed
    }
}

#[cfg(feature = "full")]
pub mod background_policy;

#[cfg(feature = "full")]
pub mod controller_policy;

pub mod writer_admission;

fn read_private_snapshot<T: serde::de::DeserializeOwned>(
    path: &Path,
) -> Result<(T, PrivateSnapshot)> {
    use sha2::{Digest as _, Sha256};
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)
        .context("opening private telemetry configuration")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.mode() & 0o077 == 0
            && metadata.nlink() == 1
            && metadata.uid() == rustix::process::geteuid().as_raw(),
        "telemetry configuration must be an owned private regular file"
    );
    let mut bytes = Vec::new();
    (&file).take(64 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 64 * 1024,
        "telemetry configuration too large"
    );
    let after = file.metadata()?;
    ensure!(
        metadata.ctime() == after.ctime()
            && metadata.ctime_nsec() == after.ctime_nsec()
            && metadata.len() == after.len()
            && metadata.mode() == after.mode()
            && metadata.nlink() == after.nlink()
            && metadata.uid() == after.uid(),
        "telemetry configuration changed during read"
    );
    let value = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid telemetry configuration"))?;
    Ok((
        value,
        PrivateSnapshot {
            file,
            digest: Sha256::digest(&bytes).into(),
            changed: (after.ctime(), after.ctime_nsec()),
        },
    ))
}

impl PluginSelection {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.plugin_id.is_empty()
                && self.plugin_id.len() <= 128
                && self
                    .plugin_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "invalid telemetry plugin id"
        );
        ensure!(
            semver::Version::parse(&self.plugin_version).is_ok(),
            "invalid telemetry plugin version"
        );
        let digest = self
            .generation_digest
            .strip_prefix("sha256:")
            .unwrap_or_default();
        ensure!(
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
            "invalid telemetry generation digest"
        );
        Ok(())
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportResult {
    pub logs_delivered: bool,
    pub metrics_delivered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otlp: Option<OtlpResult>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_metrics_rejected: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OtlpResult {
    pub enabled: bool,
    pub delivered: bool,
    pub rejected_items: u64,
}

#[cfg(feature = "full")]
pub fn controller_exporter(
    path: Option<&Path>,
    control: std::sync::Arc<crate::machine_control::MachineControl>,
    catalog: std::sync::Arc<crate::plugin_catalog::PluginCatalog>,
    fence: crate::telemetry_binding::LegacyFence,
) -> Result<Option<crate::observability::TelemetryExporter>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Configuration {
        machine_id: String,
        plugin: PluginSelection,
    }
    // A reader bridge retains evidence and stops legacy egress. It must not
    // read/adopt an obsolete private selection to synthesize managed authority.
    if !fence.allows_legacy() {
        return Ok(None);
    }
    let Some(path) = path else {
        return Ok(None);
    };
    let config: Configuration = read_private(path)?;
    config.plugin.validate()?;
    ensure!(
        !config.machine_id.is_empty() && config.machine_id.len() <= 128,
        "invalid telemetry Machine selection"
    );
    Ok(Some(std::sync::Arc::new(move |batch| {
        let selection = config.plugin.clone();
        let machine_id = config.machine_id.clone();
        let control = std::sync::Arc::clone(&control);
        let catalog = std::sync::Arc::clone(&catalog);
        let fence = fence.clone();
        Box::pin(async move {
            if !fence.allows_legacy() {
                return crate::observability::ExportReceipt::default();
            }
            // Policy is the private, exact Service selection captured at
            // startup. A composition JSON report can never select this port.
            let Ok(release) = catalog.resolve_telemetry_backend(
                &selection.plugin_id,
                &selection.plugin_version,
                &selection.generation_digest,
            ) else {
                return crate::observability::ExportReceipt::default();
            };
            let signal = batch.otlp.as_ref().map(|v| v.signal);
            let Some(operation) = release.operation_for(signal) else {
                return crate::observability::ExportReceipt::default();
            };
            let selected = control
                .connected_plugin_inventory()
                .into_iter()
                .find(|entry| {
                    entry.machine_id == machine_id && release.matches_inventory(&entry.plugin)
                });
            let Some(selected) = selected else {
                return crate::observability::ExportReceipt::default();
            };
            let Ok(binding) = control.bind_plugin_host(&machine_id, &selected.plugin, operation)
            else {
                return crate::observability::ExportReceipt::default();
            };
            let payload = match batch.otlp {
                Some(otlp) => serde_json::to_value(otlp).expect("OTLP envelope"),
                None => serde_json::json!({"logs": batch.logs, "metrics": batch.metrics}),
            };
            if !fence.allows_legacy() || !release.current(&catalog) {
                return crate::observability::ExportReceipt::default();
            }
            let result = control.invoke_plugin_host(binding, payload).await;
            // Never log commands or private endpoint errors. Only bounded lane
            // receipts reach observability; no host payload enters history.
            let receipt = result
                .ok()
                .and_then(|value| serde_json::from_value::<ExportResult>(value).ok())
                .unwrap_or_default();
            if let Some(signal) = signal {
                let Some(otlp) = receipt.otlp else {
                    return crate::observability::ExportReceipt::default();
                };
                let success = !otlp.enabled || otlp.delivered;
                return crate::observability::ExportReceipt {
                    logs_delivered: signal == crate::otlp::Signal::Logs && success,
                    metrics_delivered: signal == crate::otlp::Signal::Metrics && success,
                    traces_delivered: signal == crate::otlp::Signal::Traces && success,
                    rejected_items: otlp.rejected_items.min(crate::otlp::MAX_ITEMS as u64),
                };
            }
            crate::observability::ExportReceipt {
                logs_delivered: receipt.logs_delivered,
                metrics_delivered: receipt.metrics_delivered,
                rejected_items: u64::from(receipt.legacy_metrics_rejected),
                ..Default::default()
            }
        })
    })))
}

#[cfg(feature = "machine-host")]
mod machine {
    use super::*;
    use cowboy_plugin_sdk::{TelemetryBackendContract, TelemetryEncoding, TelemetryRoute};
    use std::time::Duration;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Configuration {
        pub plugin: PluginSelection,
        logs: Option<Endpoint>,
        metrics: Option<Endpoint>,
        traces: Option<Endpoint>,
    }

    pub struct PreparedPolicy {
        config: Configuration,
        snapshot: PrivateSnapshot,
    }

    impl PreparedPolicy {
        pub fn unchanged(&self, path: &Path) -> bool {
            let Ok((_, current)) = read_private_snapshot::<Configuration>(path) else {
                return false;
            };
            self.snapshot.matches(&current)
        }
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Endpoint {
        base_url: String,
        #[serde(default)]
        bearer_token: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct LegacyPayload {
        logs: String,
        metrics: String,
    }

    pub enum Payload {
        Legacy(LegacyPayload),
        Otlp(crate::otlp::Export),
    }

    pub fn prepare(
        path: &Path,
        selection: &PluginSelection,
        value: serde_json::Value,
        otlp: bool,
    ) -> Result<(PreparedPolicy, Payload)> {
        let policy = prepare_policy(path, selection)?;
        let payload = if otlp {
            let payload: crate::otlp::Export = serde_json::from_value(value)
                .map_err(|_| anyhow::anyhow!("invalid OTLP export payload"))?;
            payload.decode()?;
            Payload::Otlp(payload)
        } else {
            let payload: LegacyPayload = serde_json::from_value(value)
                .map_err(|_| anyhow::anyhow!("invalid telemetry export payload"))?;
            ensure!(
                payload.logs.len().saturating_add(payload.metrics.len()) <= 512 * 1024,
                "telemetry export payload too large"
            );
            Payload::Legacy(payload)
        };
        Ok((policy, payload))
    }

    /// Read and validate local authority without creating a payload or emitting
    /// HTTP. The returned inode/bytes observation is process-local, never a
    /// durable policy credential or part of the binding receipt.
    pub fn prepare_policy(path: &Path, selection: &PluginSelection) -> Result<PreparedPolicy> {
        let (config, snapshot): (Configuration, _) = read_private_snapshot(path)?;
        config.plugin.validate()?;
        ensure!(
            config.plugin.plugin_id == selection.plugin_id
                && config.plugin.plugin_version == selection.plugin_version
                && config.plugin.generation_digest == selection.generation_digest,
            "telemetry release is not enabled by Machine policy"
        );
        for endpoint in [&config.logs, &config.metrics, &config.traces]
            .into_iter()
            .flatten()
        {
            endpoint.validate()?;
        }
        Ok(PreparedPolicy { config, snapshot })
    }

    impl Endpoint {
        fn validate(&self) -> Result<()> {
            let url = url::Url::parse(&self.base_url)
                .map_err(|_| anyhow::anyhow!("invalid telemetry endpoint URL"))?;
            let loopback = url.host_str().is_some_and(|host| {
                host.trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
            });
            ensure!(
                url.scheme() == "https" || (url.scheme() == "http" && loopback),
                "telemetry endpoints require HTTPS (HTTP allowed only for literal loopback)"
            );
            ensure!(
                url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
                    && self.base_url.len() <= 2048,
                "telemetry endpoint must not embed credentials, query or fragment"
            );
            if let Some(token) = &self.bearer_token {
                ensure!(
                    !token.is_empty()
                        && token.len() <= 4096
                        && token.bytes().all(|byte| byte.is_ascii_graphic()),
                    "invalid telemetry authorization value"
                );
            }
            Ok(())
        }
    }

    pub async fn export<F, Fut>(
        contract: &TelemetryBackendContract,
        policy: &PreparedPolicy,
        payload: Payload,
        admit: &F,
    ) -> ExportResult
    where
        F: Fn() -> Fut + Sync,
        Fut: std::future::Future<Output = bool> + Send,
    {
        export_with_attempts(contract, policy, payload, admit, 2).await
    }

    /// Managed callers authorize exactly one signal/attempt. No local retry,
    /// encoding downgrade, or acquisition of a second authorization here.
    pub async fn export_once<F, Fut>(
        contract: &TelemetryBackendContract,
        policy: &PreparedPolicy,
        payload: crate::otlp::Export,
        admit: &F,
    ) -> OtlpResult
    where
        F: Fn() -> Fut + Sync,
        Fut: std::future::Future<Output = bool> + Send,
    {
        export_with_attempts(contract, policy, Payload::Otlp(payload), admit, 1)
            .await
            .otlp
            .unwrap_or(OtlpResult {
                enabled: true,
                ..Default::default()
            })
    }

    async fn export_with_attempts<F, Fut>(
        contract: &TelemetryBackendContract,
        policy: &PreparedPolicy,
        payload: Payload,
        admit: &F,
        attempts: u8,
    ) -> ExportResult
    where
        F: Fn() -> Fut + Sync,
        Fut: std::future::Future<Output = bool> + Send,
    {
        let config = &policy.config;
        let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(1))
            .timeout(Duration::from_secs(3))
            .build()
        else {
            return ExportResult::default();
        };
        let payload = match payload {
            Payload::Otlp(payload) => {
                let (route, endpoint) = match payload.signal {
                    crate::otlp::Signal::Logs => (contract.logs.as_ref(), config.logs.as_ref()),
                    crate::otlp::Signal::Metrics => {
                        (contract.metrics.as_ref(), config.metrics.as_ref())
                    }
                    crate::otlp::Signal::Traces => {
                        (contract.traces.as_ref(), config.traces.as_ref())
                    }
                };
                let receipt = post_otlp(&client, route, endpoint, &payload, admit, attempts).await;
                return ExportResult {
                    otlp: Some(receipt),
                    ..Default::default()
                };
            }
            Payload::Legacy(payload) => payload,
        };
        let metrics_route = contract.metrics.as_ref();
        let legacy_metrics_rejected = metrics_route.is_some_and(|route| {
            route.encoding == TelemetryEncoding::PrometheusText
                && !crate::metrics_egress::legacy::admitted(&payload.metrics)
        });
        let (logs_delivered, metrics_delivered) = tokio::join!(
            post(
                &client,
                contract.logs.as_ref(),
                config.logs.as_ref(),
                payload.logs,
                admit
            ),
            async {
                !legacy_metrics_rejected
                    && post(
                        &client,
                        metrics_route,
                        config.metrics.as_ref(),
                        payload.metrics,
                        admit,
                    )
                    .await
            },
        );
        ExportResult {
            logs_delivered,
            metrics_delivered,
            otlp: None,
            legacy_metrics_rejected,
        }
    }

    async fn post<F, Fut>(
        client: &reqwest::Client,
        route: Option<&TelemetryRoute>,
        endpoint: Option<&Endpoint>,
        body: String,
        admit: &F,
    ) -> bool
    where
        F: Fn() -> Fut + Sync,
        Fut: std::future::Future<Output = bool> + Send,
    {
        if body.is_empty() {
            return true;
        }
        let (Some(route), Some(endpoint)) = (route, endpoint) else {
            return false;
        };
        let Ok(mut url) = url::Url::parse(&endpoint.base_url) else {
            return false;
        };
        url.set_path(&format!(
            "{}{}",
            url.path().trim_end_matches('/'),
            route.path
        ));
        if !route.query.is_empty() {
            url.query_pairs_mut().extend_pairs(&route.query);
        }
        for attempt in 0..2 {
            let mut request = client
                .post(url.clone())
                .header(
                    reqwest::header::CONTENT_TYPE,
                    match route.encoding {
                        TelemetryEncoding::JsonLines => "application/stream+json",
                        TelemetryEncoding::PrometheusText => "text/plain; version=0.0.4",
                        TelemetryEncoding::OtlpHttpProtobuf => return false,
                    },
                )
                .body(body.clone());
            if let Some(token) = &endpoint.bearer_token {
                request = request.bearer_auth(token);
            }
            if !admit().await {
                return false;
            }
            let retry = match request.send().await {
                Ok(response) if response.status().is_success() => return true,
                Ok(response) => {
                    response.status().is_server_error()
                        || matches!(response.status().as_u16(), 408 | 429)
                }
                Err(_) => true,
            };
            if !retry || attempt == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        false
    }

    async fn post_otlp<F, Fut>(
        client: &reqwest::Client,
        route: Option<&TelemetryRoute>,
        endpoint: Option<&Endpoint>,
        payload: &crate::otlp::Export,
        admit: &F,
        attempts: u8,
    ) -> OtlpResult
    where
        F: Fn() -> Fut + Sync,
        Fut: std::future::Future<Output = bool> + Send,
    {
        // Explicitly disabled lanes stay local. Missing/incompatible routes on
        // an enabled lane are failures, never a legacy-encoding fallback.
        let Some(endpoint) = endpoint else {
            return OtlpResult::default();
        };
        let failed = || OtlpResult {
            enabled: true,
            ..Default::default()
        };
        let Some(route) = route.filter(|r| r.encoding == TelemetryEncoding::OtlpHttpProtobuf)
        else {
            return failed();
        };
        let Ok((body, count)) = payload.decode() else {
            return failed();
        };
        if payload.signal == crate::otlp::Signal::Metrics && !crate::metrics_egress::admitted(&body)
        {
            return OtlpResult {
                rejected_items: count as u64,
                ..failed()
            };
        }
        let Ok(mut url) = url::Url::parse(&endpoint.base_url) else {
            return failed();
        };
        url.set_path(&format!(
            "{}{}",
            url.path().trim_end_matches('/'),
            route.path
        ));
        for attempt in 0..attempts {
            let mut request = client
                .post(url.clone())
                .header(reqwest::header::CONTENT_TYPE, "application/x-protobuf")
                .body(body.clone());
            if let Some(token) = &endpoint.bearer_token {
                request = request.bearer_auth(token);
            }
            if !admit().await {
                return failed();
            }
            let retry = match request.send().await {
                Ok(mut response) if response.status() == reqwest::StatusCode::OK => {
                    if response
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|v| v != "application/x-protobuf")
                    {
                        return failed();
                    }
                    let mut bytes = Vec::new();
                    loop {
                        match response.chunk().await {
                            Ok(Some(chunk))
                                if bytes.len().saturating_add(chunk.len()) <= 64 * 1024 =>
                            {
                                bytes.extend_from_slice(&chunk)
                            }
                            Ok(None) => break,
                            _ => return failed(),
                        }
                    }
                    // No retries for partial success (including warning-only),
                    // invalid response bodies or a successful HTTP receipt.
                    return match crate::otlp::signal_rejected(payload.signal, &bytes, count) {
                        Ok(rejected_items) => OtlpResult {
                            enabled: true,
                            delivered: rejected_items == 0,
                            rejected_items,
                        },
                        Err(_) => failed(),
                    };
                }
                Ok(response) => matches!(response.status().as_u16(), 429 | 502 | 503 | 504),
                Err(_) => true,
            };
            if !retry || attempt + 1 == attempts {
                break;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        failed()
    }
    #[cfg(test)]
    mod tests {
        use super::*;

        #[tokio::test]
        #[cfg(feature = "full")]
        async fn custom_backend_checks_both_metrics_encodings_before_http() {
            use axum::{body::Bytes, extract::OriginalUri, http::StatusCode};
            use base64::Engine as _;
            use cowboy_provider_sdk::{Architecture, OperatingSystem, PlatformTarget};
            use serde_json::json;

            let _ = rustls::crypto::ring::default_provider().install_default();
            let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
            let app = axum::Router::new().fallback(move |uri: OriginalUri, body: Bytes| {
                let sent = sent.clone();
                async move {
                    sent.send((uri.path().to_owned(), body.to_vec())).unwrap();
                    StatusCode::OK
                }
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("telemetry.json");
            let selection = PluginSelection {
                plugin_id: "custom-metrics".into(),
                plugin_version: "1.0.0".into(),
                generation_digest: format!("sha256:{}", "a".repeat(64)),
            };
            crate::logs::storage::atomic_json(&path, &json!({
                "plugin": {"plugin_id": selection.plugin_id, "plugin_version": selection.plugin_version,
                           "generation_digest": selection.generation_digest},
                "metrics": {"base_url": endpoint},
            })).unwrap();

            let legacy = "cowboy_client_long_task_count{platform=\"web\"} 1 1788825600000\n";
            let signal = crate::otlp::Signal::Metrics;
            let (_, canonical) = crate::otlp::client_export_fixtures()
                .into_iter()
                .find(|(lane, _)| *lane == signal)
                .unwrap();
            let mut noncanonical = canonical.clone();
            // Append a length-delimited field unknown to the metrics envelope.
            noncanonical.extend_from_slice(b"\x7a\x01x");
            for (schema_version, encoding) in [
                (1, TelemetryEncoding::PrometheusText),
                (2, TelemetryEncoding::OtlpHttpProtobuf),
            ] {
                let contract = TelemetryBackendContract {
                    schema_version,
                    id: selection.plugin_id.clone(),
                    version: selection.plugin_version.clone(),
                    display_name: "Custom metrics".into(),
                    supported_platforms: vec![PlatformTarget {
                        os: OperatingSystem::Linux,
                        architecture: Architecture::X86_64,
                    }],
                    logs: None,
                    metrics: Some(TelemetryRoute {
                        encoding,
                        path: "/metrics".into(),
                        query: Default::default(),
                    }),
                    traces: None,
                };
                contract.validate().unwrap();
                for valid in [false, true] {
                    let (value, expected) = if schema_version == 1 {
                        let metrics = if valid {
                            legacy.to_owned()
                        } else {
                            legacy.replace("platform", "session_id")
                        };
                        (json!({"logs":"", "metrics": metrics}), metrics.into_bytes())
                    } else {
                        let body = if valid { &canonical } else { &noncanonical };
                        (
                            json!({"signal":signal,"protobuf":base64::engine::general_purpose::STANDARD.encode(body)}),
                            body.clone(),
                        )
                    };
                    let (policy, payload) =
                        prepare(&path, &selection, value, schema_version == 2).unwrap();
                    let result = export(&contract, &policy, payload, &|| async { true }).await;
                    if let Some(otlp) = result.otlp {
                        assert!(otlp.enabled);
                        assert_eq!(otlp.delivered, valid);
                        assert_eq!(otlp.rejected_items > 0, !valid);
                    } else {
                        assert_eq!(result.metrics_delivered, valid);
                        assert_eq!(result.legacy_metrics_rejected, !valid);
                    }
                    if valid {
                        assert_eq!(received.try_recv().unwrap(), ("/metrics".into(), expected));
                    } else {
                        assert!(received.try_recv().is_err());
                    }
                }
            }
            server.abort();
        }

        #[test]
        fn endpoint_policy_rejects_secret_urls_and_non_loopback_plaintext() {
            for url in [
                "http://example.test",
                "http://localhost:8428",
                "https://user:pass@example.test",
                "https://example.test?token=secret",
                "https://example.test#secret",
                "file:///tmp/export",
            ] {
                assert!(
                    Endpoint {
                        base_url: url.into(),
                        bearer_token: None
                    }
                    .validate()
                    .is_err()
                );
            }
            for url in [
                "http://127.0.0.1:8428",
                "http://[::1]:8428",
                "https://example.test/tenant",
            ] {
                Endpoint {
                    base_url: url.into(),
                    bearer_token: None,
                }
                .validate()
                .unwrap();
            }
            assert!(
                Endpoint {
                    base_url: "https://example.test".into(),
                    bearer_token: Some("secret\r\nX-Header: injected".into())
                }
                .validate()
                .is_err()
            );
        }

        #[tokio::test]
        #[cfg(feature = "full")]
        async fn redirects_do_not_forward_credentials_and_slow_destinations_are_bounded() {
            use std::sync::Arc;
            use std::sync::atomic::{AtomicUsize, Ordering};
            let _ = rustls::crypto::ring::default_provider().install_default();
            let count = Arc::new(AtomicUsize::new(0));
            let requests = Arc::clone(&count);
            let app = axum::Router::new().fallback(move |uri: axum::extract::OriginalUri| {
                let requests = Arc::clone(&requests);
                async move {
                    requests.fetch_add(1, Ordering::Relaxed);
                    if uri.path() == "/slow" {
                        tokio::time::sleep(Duration::from_secs(10)).await;
                    }
                    (
                        axum::http::StatusCode::TEMPORARY_REDIRECT,
                        [("location", "/credential-trap")],
                    )
                }
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = Endpoint {
                base_url: format!("http://{}", listener.local_addr().unwrap()),
                bearer_token: Some("fixture-not-real".into()),
            };
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                // Long enough that a busy machine still delivers both attempts.
                .timeout(Duration::from_millis(1000))
                .build()
                .unwrap();
            let mut route = TelemetryRoute {
                encoding: TelemetryEncoding::JsonLines,
                path: "/redirect".into(),
                query: Default::default(),
            };
            let admit = || async { true };
            assert!(
                !post(
                    &client,
                    Some(&route),
                    Some(&endpoint),
                    "{}\n".into(),
                    &admit
                )
                .await
            );
            assert_eq!(count.load(Ordering::Relaxed), 1);
            route.path = "/slow".into();
            assert!(
                !tokio::time::timeout(
                    Duration::from_secs(8),
                    post(
                        &client,
                        Some(&route),
                        Some(&endpoint),
                        "{}\n".into(),
                        &admit
                    )
                )
                .await
                .unwrap()
            );
            assert_eq!(count.load(Ordering::Relaxed), 3);
            server.abort();
        }
    }
}

#[cfg(feature = "machine-host")]
pub use machine::{PreparedPolicy, export, export_once, prepare, prepare_policy};
