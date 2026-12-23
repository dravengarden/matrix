use cowboy::analytical_query::{StringFilter, enum_filter, token_filter, valid_token};
use serde::{Deserialize, Serialize};

const FILTER_ERROR: &str = "invalid evals filter; pass up to 16 CSV values or all";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawFilters {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub execution_mode: Option<String>,
    pub session_origin: Option<String>,
    pub account_id: Option<String>,
    pub machine_id: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub(crate) struct Filters {
    provider: StringFilter,
    model: StringFilter,
    execution_mode: StringFilter,
    session_origin: StringFilter,
    account_id: StringFilter,
    machine_id: StringFilter,
}

impl Filters {
    pub fn parse(raw: RawFilters) -> Result<Self, &'static str> {
        let tokens = |raw: Option<&str>| token_filter(raw, |s| valid_token(s, 48), FILTER_ERROR);
        Ok(Self {
            provider: tokens(raw.provider.as_deref())?,
            model: tokens(raw.model.as_deref())?,
            execution_mode: enum_filter(
                raw.execution_mode.as_deref(),
                &["native", "remote", "split"],
                FILTER_ERROR,
            )?,
            session_origin: enum_filter(
                raw.session_origin.as_deref(),
                &[
                    "system",
                    "interactive",
                    "managed_child",
                    "automation",
                    "eval_trial",
                ],
                FILTER_ERROR,
            )?,
            account_id: tokens(raw.account_id.as_deref())?,
            machine_id: tokens(raw.machine_id.as_deref())?,
        })
    }

    /// The conditions on the envelope of a fact.
    pub(super) fn sql(&self) -> Result<Vec<String>, super::Failure> {
        [
            ("provider", &self.provider),
            ("model", &self.model),
            ("execution_mode", &self.execution_mode),
            ("session_origin", &self.session_origin),
            ("account_id", &self.account_id),
            ("machine_id", &self.machine_id),
        ]
        .into_iter()
        .filter_map(|(name, values)| Some((name, values.as_ref()?)))
        .map(|(name, values)| {
            super::sql::one_of(
                &format!("attributes ->> '{name}'"),
                values.iter().map(String::as_str),
            )
        })
        .collect()
    }
}

pub(crate) fn validate_stratum(
    registry: &super::MetricRegistry,
    metric: &crate::server::evals::registry::RegistryMetric,
    dimension: &str,
    value: Option<&str>,
) -> Result<(), &'static str> {
    use crate::store::eval_facts::metric_registry::StratumVocabulary;
    let valid = metric.declaration.strata.iter().any(|dim| dim == dimension)
        && value.is_none_or(|value| match registry.strata.get(dimension) {
            Some(StratumVocabulary::Closed(allowed)) => allowed.contains(value),
            Some(StratumVocabulary::Token(_)) => valid_token(value, 128),
            None => false,
        });
    valid
        .then_some(())
        .ok_or("pass a declared stratum with a valid value")
}
