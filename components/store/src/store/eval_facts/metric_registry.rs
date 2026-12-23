//! Validate a metric pack against the dimensions and measures the ledger can
//! group by. Only validated declarations enter an active registry snapshot.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, ensure};
use cowboy_plugin_sdk::{
    EvalMetricDeclaration, EvalMetricLifecycle, EvalMetricPack, EvalMetricStatistic, EvalMetricTerm,
};
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use super::{DimSpec, Family};

const SESSION_ORIGINS: &[&str] = &[
    "system",
    "managed_child",
    "automation",
    "eval_trial",
    "interactive",
];
const ENVELOPE_DIMS: &[(&str, DimSpec)] = &[
    ("provider", DimSpec::Token48),
    ("model", DimSpec::Token48),
    (
        "execution_mode",
        DimSpec::Closed(&["native", "remote", "split"]),
    ),
    ("session_origin", DimSpec::Closed(SESSION_ORIGINS)),
    ("account_id", DimSpec::Token48),
    ("machine_id", DimSpec::Token48),
];

fn metric_dim(family: Family, name: &str) -> Option<DimSpec> {
    let spec = family.spec();
    ENVELOPE_DIMS
        .iter()
        .chain(
            spec.dims
                .iter()
                .filter(|(dim, _)| spec.metric_dims.contains(dim)),
        )
        .find_map(|(dim, kind)| (*dim == name).then_some(*kind))
}

/// The name under which Vela has a dimension that a metric can group by.
#[must_use]
pub fn vela_dimension(family: Family, name: &str) -> Option<String> {
    metric_dim(family, name)?;
    Some(if ENVELOPE_DIMS.iter().any(|(dim, _)| *dim == name) {
        name.to_owned()
    } else {
        format!("dim.{name}")
    })
}

pub fn validate_pack(pack: &EvalMetricPack) -> Result<()> {
    pack.validate()?;
    for metric in &pack.metrics {
        validate_metric(metric).with_context(|| format!("metric {}", metric.id))?;
    }
    Ok(())
}

fn validate_metric(metric: &EvalMetricDeclaration) -> Result<()> {
    let origins = &metric.population.session_origin;
    ensure!(
        !origins.is_empty()
            && origins
                .iter()
                .all(|origin| SESSION_ORIGINS.contains(&origin.as_str())),
        "population requires session origins in the fact vocabulary"
    );
    let numerator = &metric.numerator;
    let family = validate_term(numerator, &metric.strata).context("numerator")?;
    if let Some(denominator) = &metric.denominator {
        let other = validate_term(denominator, &metric.strata).context("denominator")?;
        if metric.statistic == EvalMetricStatistic::Proportion {
            ensure!(family == other, "proportion terms must use the same family");
            ensure!(
                denominator.conditions.iter().all(|(dim, allowed)| {
                    numerator
                        .conditions
                        .get(dim)
                        .is_some_and(|values| values.iter().all(|value| allowed.contains(value)))
                }),
                "proportion numerator where must imply denominator where"
            );
            let subset = match (&numerator.sum, &denominator.sum) {
                (Some(numerator), Some(denominator)) => numerator
                    .iter()
                    .all(|measure| denominator.contains(measure)),
                (None, None) => numerator.count == denominator.count,
                _ => false,
            };
            ensure!(
                subset,
                "proportion requires matching counts or a subset of denominator sum measures"
            );
        }
    }
    if metric.statistic == EvalMetricStatistic::Quantile {
        ensure!(
            numerator.sum.as_deref().is_some_and(|measures| {
                matches!(measures, [measure] if family.spec().histogram_measures.contains(&measure.as_str()))
            }),
            "quantile requires a single histogram measure"
        );
    }
    Ok(())
}

fn validate_term(term: &EvalMetricTerm, strata: &[String]) -> Result<Family> {
    let family =
        Family::parse(&term.family).with_context(|| format!("unknown family {}", term.family))?;
    let measures = family.spec().measures;
    for measure in term
        .sum
        .iter()
        .flatten()
        .chain(term.count.iter().filter(|count| *count != "$facts"))
    {
        ensure!(
            measures.contains(&measure.as_str()),
            "unknown measure {measure}"
        );
    }
    for (dim, values) in &term.conditions {
        let kind =
            metric_dim(family, dim).with_context(|| format!("{dim} is not a metric dimension"))?;
        ensure!(
            values.iter().all(|value| kind.accepts(value)),
            "invalid vocabulary value for {dim}"
        );
    }
    for dim in strata {
        ensure!(
            metric_dim(family, dim).is_some(),
            "stratum {dim} is not a metric dimension"
        );
    }
    Ok(family)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PackGeneration {
    pub id: String,
    pub version: String,
    pub generation_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RejectedPack {
    pub id: String,
    pub version: String,
    #[serde(skip)]
    pub generation_digest: String,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RegistryMetric {
    pub pack: String,
    #[serde(flatten)]
    pub declaration: EvalMetricDeclaration,
}

impl RegistryMetric {
    /// Restrict a query to origins declared by the pack, including for an
    /// unrestricted ("all") filter.
    #[must_use]
    pub fn session_origins(&self, requested: &[String]) -> BTreeSet<&str> {
        self.declaration
            .population
            .session_origin
            .iter()
            .filter(|origin| {
                requested.is_empty() || requested == ["all"] || requested.contains(origin)
            })
            .map(String::as_str)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum StratumVocabulary {
    Closed(BTreeSet<&'static str>),
    Token(&'static str),
}

#[derive(Debug)]
pub struct MetricRegistry {
    pub digest: String,
    pub packs: BTreeMap<String, PackGeneration>,
    pub rejected: BTreeMap<String, RejectedPack>,
    metrics: BTreeMap<String, RegistryMetric>,
    pub strata: BTreeMap<String, StratumVocabulary>,
}

impl MetricRegistry {
    #[must_use]
    pub fn build<'a>(
        packs: impl IntoIterator<Item = (PackGeneration, &'a EvalMetricPack)>,
    ) -> Self {
        let mut registry = Self {
            digest: String::new(),
            packs: BTreeMap::new(),
            rejected: BTreeMap::new(),
            metrics: BTreeMap::new(),
            strata: BTreeMap::new(),
        };
        for &(dim, kind) in ENVELOPE_DIMS {
            add_vocabulary(&mut registry.strata, dim, kind);
        }
        for (generation, pack) in packs {
            let id = &generation.id;
            if let Err(error) = validate_pack(pack) {
                registry.rejected.insert(
                    id.clone(),
                    RejectedPack {
                        id: generation.id,
                        version: generation.version,
                        generation_digest: generation.generation_digest,
                        error: format!("{error:#}"),
                    },
                );
                continue;
            }
            for declaration in &pack.metrics {
                let metric_id = format!("{id}/{}", declaration.id);
                let mut declaration = declaration.clone();
                declaration.id.clone_from(&metric_id);
                for term in std::iter::once(&declaration.numerator).chain(&declaration.denominator)
                {
                    let family = Family::parse(&term.family).expect("validated family");
                    for dim in &declaration.strata {
                        if let Some(kind) = metric_dim(family, dim) {
                            add_vocabulary(&mut registry.strata, dim, kind);
                        }
                    }
                }
                registry.metrics.insert(
                    metric_id,
                    RegistryMetric {
                        pack: id.clone(),
                        declaration,
                    },
                );
            }
            registry.packs.insert(id.clone(), generation);
        }
        let identities: Vec<_> = registry
            .packs
            .values()
            .map(|pack| (&pack.id, &pack.version, &pack.generation_digest))
            .collect();
        let bytes = serde_json::to_vec(&identities).expect("pack generation tuples serialize");
        registry.digest = format!("sha256:{:x}", Sha256::digest(bytes));
        registry
    }

    #[must_use]
    pub fn metric(&self, id: &str) -> Option<&RegistryMetric> {
        self.metrics.get(id).filter(|metric| visible(metric))
    }

    pub fn metrics(&self) -> impl Iterator<Item = &RegistryMetric> {
        self.metrics.values().filter(|metric| visible(metric))
    }

    /// The registry read includes retired declarations as well as live ones.
    #[must_use]
    pub fn declarations(&self) -> &BTreeMap<String, RegistryMetric> {
        &self.metrics
    }
}

fn visible(metric: &RegistryMetric) -> bool {
    metric.declaration.lifecycle != EvalMetricLifecycle::Retired
}

fn add_vocabulary(strata: &mut BTreeMap<String, StratumVocabulary>, dim: &str, kind: DimSpec) {
    let closed = match kind {
        DimSpec::Closed(values) => Some(values),
        DimSpec::Bool => Some(&["false", "true"][..]),
        _ => None,
    };
    let vocabulary = strata
        .entry(dim.to_owned())
        .or_insert_with(|| StratumVocabulary::Closed(BTreeSet::new()));
    match (closed, &mut *vocabulary) {
        (Some(values), StratumVocabulary::Closed(existing)) => existing.extend(values),
        (None, _) => *vocabulary = StratumVocabulary::Token("token"),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn pack(metric: &Value) -> EvalMetricPack {
        let mut declaration = json!({
            "id": "fixture", "version": 1, "title": "Fixture",
            "description": "Fixture metric", "domain": "fixture", "role": "driver",
            "statistic": "proportion",
            "numerator": {"family": "turn", "sum": ["cache_read"], "where": {}},
            "denominator": {"family": "turn", "sum": ["cache_read", "cache_write"], "where": {}},
            "unit": "ratio", "direction": "higher_is_better",
            "population": {"session_origin": ["interactive", "managed_child"]},
            "strata": ["provider", "model", "execution_mode"],
            "min_units": 30, "lifecycle": "active", "owner": "matrix"
        });
        declaration
            .as_object_mut()
            .unwrap()
            .extend(metric.as_object().unwrap().clone());
        serde_json::from_value(json!({
            "schema": "matrix.eval_metric_pack/v1", "registry_api": 1, "metrics": [declaration]
        }))
        .unwrap()
    }

    #[test]
    fn first_party_eval_packs_validate() {
        let sources = [
            (
                "evals-cache",
                include_str!("../../../../../plugins/evals-cache/pack.json"),
            ),
            (
                "evals-tools",
                include_str!("../../../../../plugins/evals-tools/pack.json"),
            ),
            (
                "evals-mcp",
                include_str!("../../../../../plugins/evals-mcp/pack.json"),
            ),
        ];
        let mut count = 0;
        for (id, source) in sources {
            let pack: EvalMetricPack = serde_json::from_str(source).unwrap();
            validate_pack(&pack).unwrap_or_else(|error| panic!("{id}: {error:#}"));
            assert_eq!(pack.metrics.len(), 5, "{id}");
            count += pack.metrics.len();
        }
        assert_eq!(count, 15);
    }

    #[test]
    fn invalid_pack_terms_are_refused() {
        for (metric, error) in [
            (
                json!({"numerator":{"family":"missing","count":"$facts","where":{}}}),
                "unknown family",
            ),
            (
                json!({"numerator":{"family":"turn","sum":["missing"],"where":{}}}),
                "unknown measure",
            ),
            (
                json!({"numerator":{"family":"user_turn","count":"$facts","where":{"text_key":["deadbeefdeadbeef"]}}}),
                "not a metric dimension",
            ),
            (
                json!({"numerator":{"family":"turn","sum":["cache_read"],"where":{"renewed":["true"]}}}),
                "invalid vocabulary",
            ),
            (
                json!({"numerator":{"family":"turn","sum":["cache_read"],"where":{"execution_mode":["wrong"]}}}),
                "invalid vocabulary",
            ),
            (
                json!({"numerator":{"family":"turn","sum":["cache_read"],"where":{"provider":["INVALID"]}}}),
                "invalid vocabulary",
            ),
            (
                json!({"statistic":"quantile","quantile":0.95,"denominator":null,"numerator":{"family":"turn","sum":["cache_read"],"where":{}}}),
                "single histogram",
            ),
            (
                json!({"statistic":"quantile","quantile":0.95,"denominator":null,"numerator":{"family":"turn","sum":["idle_gap_ms","duration_ms"],"where":{}}}),
                "single histogram",
            ),
            (
                json!({"denominator":{"family":"turn","sum":["cache_read","cache_write"],"where":{"renewed":[false]}}}),
                "must imply",
            ),
            (
                json!({"denominator":{"family":"turn","sum":["cache_write"],"where":{}}}),
                "subset",
            ),
            (
                json!({"denominator":{"family":"turn","count":"cache_read","where":{}}}),
                "matching counts",
            ),
            (
                json!({"denominator":{"family":"tool_call","count":"$facts","where":{}}}),
                "same family",
            ),
            (
                json!({"statistic":"ratio","strata":["renewed"],"denominator":{"family":"tool_call","count":"$facts","where":{}}}),
                "stratum renewed",
            ),
            (
                json!({"population":{"session_origin":["missing"]}}),
                "population requires",
            ),
            (
                json!({"numerator":{"family":"turn","sum":["cache_read","cache_read"],"where":{}}}),
                "distinct",
            ),
            (
                json!({"numerator":{"family":"turn","sum":["cache_read"],"count":"$facts","where":{}}}),
                "exactly one",
            ),
        ] {
            let result = validate_pack(&pack(&metric)).unwrap_err();
            assert!(
                format!("{result:#}").contains(error),
                "{metric}: {result:#}"
            );
        }
    }

    #[test]
    fn registry_digest_is_stable_and_population_can_only_narrow() {
        let pack = pack(&json!({}));
        let generation = |id: &str| PackGeneration {
            id: id.to_owned(),
            version: "1.0.0".to_owned(),
            generation_digest: format!("fixture-{id}"),
        };
        let first = MetricRegistry::build([(generation("b"), &pack), (generation("a"), &pack)]);
        let reordered = MetricRegistry::build([(generation("a"), &pack), (generation("b"), &pack)]);
        assert_eq!(first.digest, reordered.digest);
        assert_ne!(
            first.digest,
            MetricRegistry::build([(generation("a"), &pack)]).digest
        );
        let metric = first.metric("a/fixture").unwrap();
        assert_eq!(
            metric.session_origins(&["all".into()]),
            ["interactive", "managed_child"].into()
        );
        assert_eq!(
            metric.session_origins(&["interactive".into(), "automation".into()]),
            ["interactive"].into()
        );
        assert!(metric.session_origins(&["automation".into()]).is_empty());
    }
}
