# Eval views

Run `nix develop -c just check-actors actors/eval-views` from the repository
root. This builds an unsigned, stateless test Pack. It has no production
registration, signing key, persisted state or effects.

## Boundary

Use the [generated contract](contract.tsp) for one `POST /view` with
`{nowMs, facts: [snapshot]}`. Empty facts produce an empty overview for
offline replay. A successful response is `{tag, value}`. The command and
answer must each fit 1 MiB. An invalid or incomplete snapshot must never
be treated as a successful scan. Only the view answer admits fractions.

Rust owns authorization, query resolution, scanning, source errors, the
deadline and the response budget. It also owns registry metadata, release
markers, exemplar visibility and sampling keys, signed cursors, final
paging and byte limits. Join these fields to the projection only after
checking the answer. Keep identifiers, checkpoints and raw facts private.

The existing `Slice::fold` and `Slice::total` reductions must run before
the view. For each window, bucket and stratum, apply term masks, deduplicate
missing measures and combine counts, sums and sparse log2 bins by session
incarnation. Assign increasing numeric ordinals in Rust cluster-key order,
shared by **all** sides of the request. Each cell has at most one entry per
ordinal. Mean denominators count matched numerator contributions. The mean
itself uses the number of exposed incarnations. A null cell means exhausted
work. An empty cell means no exposure. Each window total pairs its nullable
cell with the independent count of facts without session identity, even when
the fold exhausted its budget.

Pass the quantile as an integer numerator and scale. Each bootstrap seed
is the first eight SHA-256 bytes of the existing Rust seed string as two
little-endian unsigned words. For series strata collapsed into `other`,
supply the seed for the final line at that bucket. Start with the remaining
point allowance. The returned budget reports points consumed by this call.
Never combine estimates, confidence intervals or ranks calculated separately
on unrelated pages. A paired comparison needs both sides in one call.

| Tag | Snapshot and projection |
| --- | --- |
| metric | Total, optional series buckets, optional distribution measure and optional chronological control days including empty days. Returns chart points, limits, signals, log2 buckets and ECDF. |
| compare | Two totals and the paired seed. Returns both summaries, shared unit count and absolute and relative changes. |
| overview | Ordered metrics with current and previous totals, update times and optional spark buckets. Returns domain rows with coverage and deltas. |
| drilldown | All strata in source order before cursor filtering. Returns ordered rows after shrinkage and excess-share calculation. |
| health | Scoped capture counts, lane and projector reports. Returns ages, capture totals and lane p95s. Rust joins the probe status and ledger and registry metadata. |

## Measurement and limits

The synthetic workerd test used fresh workers, a health request and a
local socket per page, two in flight. It checked the summed output for
2,000,000 rows. Five measures per row took 11.29 s for 489 pages. Nine
measures took 17.41 s for 800 pages of 2,500 rows, already beyond the 15 s
query deadline. Both runs used a generated row decoder and a simple sum.
They excluded database reads, Rust validation and statistical inference.

A single pre-grouped 4,096-unit proportion cell for the same event count
took about 50 ms in the unsigned Pack including worker startup. This is a
bounded example. High-cardinality cells, oversized snapshots and bootstrap
work beyond the deadline still need the Rust path. Keep the active Rust
renderer until the host can serve the entire supported range. Never
truncate units to fit a view.

The tests use the same synthetic vectors as `components/evals-stats`.
View numbers are checked within `1e-9 * max(1, abs(expected))`. The
beta-binomial fit stops at Rust’s `1e-7` for both gradient and step. Tests
check its posterior means at the same fixed view tolerance and its internal
prior at the vector’s declared tolerance. A separate `1e-10` solve retains
the full precision check against the polished SciPy reference. Field sets,
array lengths, ordering, missing values and reason codes must agree exactly.

[Recorded projections](tests/recorded.json) come from the Rust
`query::tests::run_fixture` with the cache registry and its two-unit
minimum. The metric, provider comparison and provider breakdown use 12
turns on one day. The overview uses 21 turns on each of two days eight
days apart. The fixture retains the numerical projections and their
labels. Request fingerprints, cursors and host metadata stay outside it.
