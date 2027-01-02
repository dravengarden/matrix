//! What one account used within a chosen time.
use super::*;

/// What one account used within a time of at most 30 days, by hour up to a day
/// and else by day. Each place of the account is one short read.
pub(super) fn ranges(all: Routes, db: Journal) -> Router {
    const HOUR: u64 = 3_600_000;
    read_with("/v1/settings/usage-range", move |headers| {
        let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
        let label = text(crate::http::READS).unwrap_or_default();
        let (from, to) = text("matrix-range")
            .and_then(|range| range.split_once('-'))
            .and_then(|(from, to)| Some((from.parse().ok()?, to.parse().ok()?)))
            .filter(|(from, to): &(u64, u64)| from < to && to - from <= 720 * HOUR)
            .context("a range is two times of at most 30 days")?;
        let step = if to - from <= 24 * HOUR {
            HOUR
        } else {
            24 * HOUR
        };
        let mut steps = BTreeMap::new();
        let mut since: Option<u64> = None;
        for (scope, place) in places(&all, label) {
            let account = place.account.as_ref().filter(|a| a.provider == "codex");
            let Some(g) = account.and_then(|a| a.generation()) else {
                continue;
            };
            let (first, rows) = db.read_with(|tx| {
                Ok((
                    crate::join::usage_totals::first(tx, scope, g, now())?,
                    crate::join::usage_totals::range(tx, scope, g, (from, to, step))?,
                ))
            })?;
            since = since.into_iter().chain(first).min();
            for (at, more) in rows {
                let all = match steps.remove(&at) {
                    Some(all) => crate::join::usage_totals::add_totals(all, more),
                    None => more,
                };
                steps.insert(at, all);
            }
        }
        let total = steps
            .values()
            .cloned()
            .reduce(crate::join::usage_totals::add_totals);
        let timeline: Vec<_> = steps
            .into_iter()
            .map(|(at, totals)| serde_json::json!({"at_ms":at,"totals":totals}))
            .collect();
        Ok(
            serde_json::json!({"from_ms":from,"to_ms":to,"since_ms":since,
            "bucket":if step == HOUR {"hour"} else {"day"},"totals":total,"timeline":timeline}),
        )
    })
}
