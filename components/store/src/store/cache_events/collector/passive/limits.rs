use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    provider: String,
    status: u16,
    observed_at: DateTime<Utc>,
    headers: BTreeMap<String, String>,
}

#[derive(Default)]
pub(super) struct Latest {
    pub latest: Option<Snapshot>,
    pub retry: Option<Retry>,
}

#[derive(Serialize)]
pub(super) struct Retry {
    observed_at: DateTime<Utc>,
    retry_after: String,
}

impl Latest {
    pub fn observe(&mut self, snapshot: Snapshot) {
        if snapshot.status == 429
            && let Some(retry_after) = snapshot.headers.get("retry-after")
            && self
                .retry
                .as_ref()
                .is_none_or(|r| r.observed_at < snapshot.observed_at)
        {
            self.retry = Some(Retry {
                observed_at: snapshot.observed_at,
                retry_after: retry_after.clone(),
            });
        }
        if self
            .latest
            .as_ref()
            .is_none_or(|r| r.observed_at < snapshot.observed_at)
        {
            self.latest = Some(snapshot);
        }
    }
}

impl Snapshot {
    pub fn parse(binding: &str, raw: &Value) -> Option<Self> {
        let provider = raw["provider"].as_str()?;
        if !matches!(
            (binding, provider),
            ("matrix-pi-anthropic", "anthropic") | ("matrix-pi-openai", "openai")
        ) {
            return None;
        }
        let status = u16::try_from(raw["status"].as_u64()?).ok()?;
        if !matches!(status,200..=299|429|500..=599) {
            return None;
        }
        let observed_at = DateTime::parse_from_rfc3339(raw["observed_at"].as_str()?).ok()?;
        if observed_at.offset().local_minus_utc() != 0 {
            return None;
        }
        let mut headers = BTreeMap::new();
        for (name, value) in raw["headers"].as_object()? {
            if let Some(v) = value.as_str()
                && valid(provider, name, v)
            {
                headers.insert(name.clone(), v.to_owned());
            }
        }
        (!headers.is_empty()).then(|| Self {
            provider: provider.into(),
            status,
            observed_at: observed_at.to_utc(),
            headers,
        })
    }
}

fn valid(provider: &str, name: &str, value: &str) -> bool {
    if value.is_empty() || value.len() > 128 {
        return false;
    }
    if name == "retry-after" {
        return time(value);
    }
    let Some((budget, field)) = (if provider == "anthropic" {
        name.strip_prefix("anthropic-ratelimit-")
            .and_then(|s| s.rsplit_once('-'))
    } else {
        name.strip_prefix("x-ratelimit-")
            .and_then(|s| s.split_once('-'))
            .map(|(f, b)| (b, f))
    }) else {
        return false;
    };
    matches!(
        budget,
        "requests" | "tokens" | "input-tokens" | "output-tokens"
    ) && match field {
        "limit" | "remaining" => {
            value.bytes().all(|b| b.is_ascii_digit()) && value.parse::<u64>().is_ok()
        }
        "reset" => time(value),
        _ => false,
    }
}

fn time(mut value: &str) -> bool {
    if DateTime::parse_from_rfc3339(value).is_ok()
        || (value.ends_with(" GMT") && DateTime::parse_from_rfc2822(value).is_ok())
    {
        return true;
    }
    let mut duration = false;
    while !value.is_empty() {
        let n = value
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(value.len());
        let (number, rest) = value.split_at(n);
        if number.starts_with('.')
            || number.ends_with('.')
            || !number.parse::<f64>().is_ok_and(f64::is_finite)
        {
            return false;
        }
        if rest.is_empty() {
            return !duration;
        }
        let Some(tail) = rest
            .strip_prefix("ms")
            .or_else(|| rest.strip_prefix(['d', 'h', 'm', 's']))
        else {
            return false;
        };
        duration = true;
        value = tail;
    }
    duration
}
