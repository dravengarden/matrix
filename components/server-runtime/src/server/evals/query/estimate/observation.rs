//! Project only reduced, authorized groups. Scope, cluster names, queries,
//! registry digests and cursors never cross the worker boundary.
use super::{Aggregate, ClusterKey, RegistryMetric, Statistic, quantile};
use crate::pack_views::{Comparisons, Fact, View, reader::Reader};
use crate::server::evals::query::{POINT_LIMIT, Scope};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

type SessionKey = BTreeMap<ClusterKey, usize>;

pub(in crate::server::evals) struct Observation {
    tag: &'static str,
    reader: Reader,
    owner: String,
    counts: Arc<Comparisons>,
    keys: SessionKey,
    left: usize,
    pub input: Value,
}

pub(in crate::server::evals) fn seed(text: &str) -> Value {
    let bytes = Sha256::digest(text.as_bytes());
    let word = |n: usize| u32::from_le_bytes([bytes[n], bytes[n + 1], bytes[n + 2], bytes[n + 3]]);
    json!({"lo":word(0),"hi":word(4)})
}

pub(in crate::server::evals) fn metric(m: &RegistryMetric) -> Value {
    let d = &m.declaration;
    let mut value = json!({"id":d.id,"statistic":d.statistic,"min_units":d.min_units});
    if d.statistic == Statistic::Quantile {
        // Use the shortest decimal representation that round trips exactly.
        let q = quantile(m);
        let mut scale = 1_u64;
        while scale <= 1_000_000_000_000_000 {
            let numerator = (q * scale as f64).round() as u64;
            if numerator as f64 / scale as f64 == q {
                value["scale"] = json!(scale);
                value["quantile"] = json!(numerator);
                break;
            }
            scale *= 10;
        }
    }
    value
}

fn integer(x: f64) -> Option<i64> {
    (x.abs() < 9_007_199_254_740_992. && x.fract() == 0.).then_some(x as i64)
}

impl Observation {
    pub(in crate::server::evals) fn new(
        view: &Arc<View>,
        scope: &Scope,
        now: i64,
        tag: &'static str,
        counts: Arc<Comparisons>,
    ) -> Option<Self> {
        let owner = match scope {
            Scope::Product(p) => p.user_id.clone(),
            Scope::Admin(id) => format!("admin:{id}"),
        };
        let Ok(reader) = Reader::begin(view, &owner, now) else {
            counts.missed(tag, "admission");
            return None;
        };
        Some(Self {
            tag,
            reader,
            owner,
            counts,
            keys: BTreeMap::new(),
            left: 1024 * 1024,
            input: Value::Null,
        })
    }

    pub(in crate::server::evals) fn unavailable(self, reason: &'static str) {
        self.counts.missed(self.tag, reason);
    }

    pub(in crate::server::evals) fn reject(&mut self) {
        self.left = 0;
    }

    // Bound the intermediate tree as it grows. The generic host also checks
    // the exact encoded length, including escaping and the command envelope.
    pub(in crate::server::evals) fn reserve(&mut self, n: usize) -> bool {
        if self.reader.expired() || n >= self.left {
            self.left = 0;
            return false;
        }
        self.left -= n;
        true
    }

    pub(in crate::server::evals) fn start(&mut self, m: &RegistryMetric) {
        self.input = json!({"tag":self.tag,"metric":metric(m),"remaining":POINT_LIMIT});
    }

    // Session exclusions come from the scan, independently of fold completion.
    pub(in crate::server::evals) fn total(
        &mut self,
        cell: Option<&Aggregate>,
        excluded: u64,
        random: Option<&str>,
    ) -> Value {
        let mut total = json!({"excluded":excluded});
        total["cell"] = cell.map_or(Value::Null, |cell| self.cell(cell, random));
        total
    }

    pub(in crate::server::evals) fn cell(
        &mut self,
        cell: &Aggregate,
        random: Option<&str>,
    ) -> Value {
        if cell.clusters.len() > 4096 || !self.reserve(64 + 48 * cell.clusters.len()) {
            self.left = 0;
            return Value::Null;
        }
        let mut units = Vec::with_capacity(cell.clusters.len());
        for (key, cluster) in &cell.clusters {
            let (Some(numerator), Some(denominator)) =
                (integer(cluster.numerator), integer(cluster.denominator))
            else {
                self.left = 0;
                return Value::Null;
            };
            if !self.reserve(24 * cluster.histogram.len()) {
                return Value::Null;
            }
            let index = if let Some(index) = self.keys.get(key) {
                *index
            } else {
                if !self.reserve(key.session_id.len()) {
                    return Value::Null;
                }
                let index = self.keys.len();
                self.keys.insert(key.clone(), index);
                index
            };
            let mut unit = json!({"key":index,"numerator":numerator,"denominator":denominator});
            if !cluster.histogram.is_empty() {
                unit["bins"] = Value::Array(
                    cluster
                        .histogram
                        .iter()
                        .map(|(bits, count)| json!({"bits":bits,"count":count}))
                        .collect(),
                );
            }
            units.push(unit);
        }
        let mut value = json!({"events":cell.n_events,"missing":cell.measure_absent});
        value["units"] = Value::Array(units);
        if let Some(text) = random {
            value["seed"] = seed(text);
        }
        value
    }

    pub(in crate::server::evals) fn buckets<'a>(
        &mut self,
        groups: impl Iterator<Item = (i64, &'a Aggregate)>,
        series: Option<(&str, u64)>,
    ) -> Value {
        let mut buckets = Vec::new();
        for (at, cell) in groups {
            if !self.reserve(24) {
                break;
            }
            let random = series.map(|(seed, hash)| format!("{seed}|{hash}|{at}"));
            buckets.push(json!({"at":at,"cell":self.cell(cell,random.as_deref())}));
        }
        Value::Array(buckets)
    }

    fn finish(mut self) -> Option<(Reader, Fact)> {
        if self.left == 0 || self.reader.expired() {
            self.counts.missed(
                self.tag,
                if self.reader.expired() {
                    "snapshot_timeout"
                } else {
                    "snapshot_rejected"
                },
            );
            return None;
        }
        let mut ranks = vec![0; self.keys.len()];
        for (rank, index) in self.keys.into_values().enumerate() {
            ranks[index] = rank;
        }
        renumber(&mut self.input, &ranks);
        Some((self.reader, Fact::new(self.owner, self.input)))
    }

    pub(in crate::server::evals) fn compare(self, body: &Value, fields: &[&str]) {
        let selected: BTreeMap<_, _> = fields.iter().map(|&field| (field, &body[field])).collect();
        self.compare_expected(&selected)
    }

    pub(in crate::server::evals) fn compare_expected(self, expected: &impl serde::Serialize) {
        let counts = self.counts.clone();
        let tag = self.tag;
        let Some((reader, fact)) = self.finish() else {
            return;
        };
        let mut bytes = vec![0; 1024 * 1024];
        let mut buffer = bytes.as_mut_slice();
        if serde_json::to_writer(&mut buffer, expected).is_err() {
            counts.missed(tag, "expected_encoding");
            return;
        }
        let left = buffer.len();
        let Ok(value) = serde_json::from_slice::<Value>(&bytes[..bytes.len() - left]) else {
            counts.missed(tag, "expected_encoding");
            return;
        };
        reader.compare(tag, fact, json!({"tag":tag,"value":value}), counts);
    }
}

// Encounter order can differ between sides. Restore BTreeMap order across
// the entire snapshot so paired draws use precisely the same random indices.
fn renumber(value: &mut Value, ranks: &[usize]) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|item| renumber(item, ranks)),
        Value::Object(fields) => {
            if let Some(key) = fields.get_mut("key")
                && let Some(i) = key.as_u64()
            {
                *key = json!(ranks[i as usize]);
            } else {
                for item in fields.values_mut() {
                    renumber(item, ranks);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_views_shared_keys_follow_cluster_order_across_both_sides() {
        let mut input =
            json!({"a":{"units":[{"key":0},{"key":1}]},"b":{"units":[{"key":2},{"key":0}]}});
        renumber(&mut input, &[1, 2, 0]);
        assert_eq!(
            input,
            json!({"a":{"units":[{"key":1},{"key":2}]},"b":{"units":[{"key":0},{"key":1}]}})
        );
        assert_eq!(integer(-2.), Some(-2));
        for invalid in [0.1, f64::INFINITY, 9_007_199_254_740_992.] {
            assert_eq!(integer(invalid), None);
        }
        assert_eq!(
            seed("abc"),
            json!({"lo":0xbf1678ba_u32,"hi":0xeacf018f_u32})
        );
    }
}
