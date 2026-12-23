//! Vela, the store of logs on this host. Its collector takes records over
//! OTLP/HTTP, and its command reads them with [`sql`].

#[cfg(test)]
pub(crate) mod fixture;
pub mod sql;

use std::net::IpAddr;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

const MAX_ANSWER: usize = 16 * 1024;

#[derive(Clone, Debug)]
pub struct Sender {
    client: reqwest::Client,
    endpoint: Url,
}

impl Sender {
    /// Records leave only to this host, so nothing but loopback is accepted.
    pub fn new(url: &str, timeout: Duration) -> Result<Self> {
        let url = Url::parse(url).context("invalid Vela URL")?;
        let loopback = url
            .host_str()
            .map(|host| host.trim_matches(['[', ']']))
            .and_then(|host| host.parse::<IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        ensure!(
            url.scheme() == "http" && loopback,
            "Records go only to a Vela collector with http on a loopback address"
        );
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(timeout)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            endpoint: url.join("/v1/logs")?,
        })
    }

    /// Returns after Vela has answered that it took all records. After an
    /// error it can still have them, so a retry needs the same `vela.key`.
    pub async fn send(&self, service: &str, records: Vec<Value>) -> Result<()> {
        let count = records.len();
        let body = json!({"resourceLogs": [{
            "resource": {"attributes": [attribute("service.name", &json!(service))?]},
            "scopeLogs": [{"logRecords": records}],
        }]});
        let mut response = self
            .client
            .post(self.endpoint.clone())
            .json(&body)
            .send()
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "Vela answered with status {}",
            response.status()
        );
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                answer.len() + chunk.len() <= MAX_ANSWER,
                "Vela sent too long an answer"
            );
            answer.extend_from_slice(&chunk);
        }
        ensure!(
            accepts_all(&answer),
            "Vela did not accept all of {count} records"
        );
        Ok(())
    }
}

/// A finite reason for a failed [`Sender::send`].
#[must_use]
pub fn failure(error: &anyhow::Error) -> &'static str {
    match error.downcast_ref::<reqwest::Error>() {
        Some(error) if error.is_timeout() => "vela_timeout",
        Some(error) if error.is_connect() => "vela_unreachable",
        Some(_) => "vela_transport",
        None => "vela_refused",
    }
}

pub fn attribute(name: &str, value: &Value) -> Result<Value> {
    let value = match value {
        Value::String(text) => json!({"stringValue": text}),
        Value::Bool(flag) => json!({"boolValue": flag}),
        Value::Number(number) if number.is_i64() => json!({"intValue": number.to_string()}),
        Value::Number(number) if number.is_f64() => json!({"doubleValue": number}),
        _ => bail!("record has an unexpected value for {name}"),
    };
    Ok(json!({"key": name, "value": value}))
}

/// Whether this is the answer of OTLP that nothing was rejected. The count can
/// be a string, as JSON has 64-bit integers.
fn accepts_all(answer: &[u8]) -> bool {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Answer {
        #[serde(default)]
        partial_success: Partial,
    }
    #[derive(Default, Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Partial {
        #[serde(default)]
        rejected_log_records: Value,
        #[serde(default, rename = "errorMessage")]
        _error_message: Option<String>,
    }
    // A struct can also be read from an array.
    answer.trim_ascii_start().starts_with(b"{")
        && serde_json::from_slice::<Answer>(answer).is_ok_and(|answer| {
            let rejected = answer.partial_success.rejected_log_records;
            rejected.is_null() || rejected == 0 || rejected == "0"
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_leave_only_to_this_host() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let sender = |url| Sender::new(url, Duration::from_secs(1));
        for url in ["http://127.0.0.1:4318", "http://[::1]:4318/"] {
            assert_eq!(sender(url).unwrap().endpoint.path(), "/v1/logs");
        }
        for url in [
            "https://127.0.0.1:4318",
            "http://192.0.2.1:4318",
            "http://localhost.example:4318",
            "vela",
        ] {
            assert!(sender(url).is_err(), "{url}");
        }
    }

    #[test]
    fn only_an_answer_that_accepts_all_is_a_success() {
        for answer in [
            "{}",
            r#"{"partialSuccess":{}}"#,
            r#"{"partialSuccess":{"rejectedLogRecords":"0","errorMessage":""}}"#,
            r#"{"partialSuccess":{"rejectedLogRecords":0}}"#,
        ] {
            assert!(accepts_all(answer.as_bytes()), "{answer}");
        }
        for answer in [
            "",
            "null",
            "[]",
            r#"[{"rejectedLogRecords":0}]"#,
            r#"{"error":"storage unavailable"}"#,
            r#"{"partialSuccess":{"rejectedLogRecords":"1"}}"#,
            r#"{"partialSuccess":{"rejectedLogRecords":2}}"#,
        ] {
            assert!(!accepts_all(answer.as_bytes()), "{answer}");
        }
    }
}
