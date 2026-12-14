use super::ModelRow;
use chrono::{DateTime, NaiveDate};
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Catalog {
    price: Vec<Price>,
}

#[derive(Deserialize)]
struct Price {
    provider: String,
    model: String,
    effective_from: NaiveDate,
    input: Rate,
    cache_read: Rate,
    cache_write_5m: Rate,
    cache_write_1h: Rate,
    output: Rate,
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct Rate(u128);

impl TryFrom<String> for Rate {
    type Error = anyhow::Error;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let (whole, fraction) = value.split_once('.').unwrap_or((&value, ""));
        if fraction.len() > 6 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            anyhow::bail!("model prices support up to six decimal places");
        }
        let whole = whole.parse::<u32>()?;
        let fraction = format!("{fraction:0<6}").parse::<u32>()?;
        Ok(Self(u128::from(whole) * 1_000_000 + u128::from(fraction)))
    }
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    toml::from_str(include_str!("../../../../../../../models/prices.toml"))
        .expect("checked-in model rates")
});

// Millionths of a dollar per million tokens, summed before display rounding.
// The current table contains standard rates only, no long-context thresholds.
pub(super) fn estimate(provider: &str, at: i64, row: &ModelRow) -> Option<u128> {
    let (prefix, family) = match provider {
        "matrix-pi-anthropic" => ("anthropic/", "claude-code"),
        "matrix-pi-openai" => ("openai/", "codex"),
        _ => return None,
    };
    let model = row.model.strip_prefix(prefix).unwrap_or(&row.model);
    let date = DateTime::from_timestamp_millis(at)?.date_naive();
    let price = CATALOG
        .price
        .iter()
        .filter(|p| {
            p.provider == family
                && p.effective_from <= date
                && p.model
                    .strip_suffix('*')
                    .map_or(p.model == model, |prefix| model.starts_with(prefix))
        })
        .max_by_key(|p| (p.model == model, p.model.len(), p.effective_from))?;
    let short = row.write_5m.unwrap_or(0);
    let long = row.write_1h.unwrap_or(0);
    let fresh = row
        .input
        .checked_sub(row.read)?
        .checked_sub(short)?
        .checked_sub(long)?;
    Some(
        u128::from(fresh) * price.input.0
            + u128::from(row.read) * price.cache_read.0
            + u128::from(short) * price.cache_write_5m.0
            + u128::from(long) * price.cache_write_1h.0
            + u128::from(row.output) * price.output.0,
    )
}
