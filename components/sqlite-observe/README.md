# SQLite observe, phase 1

This crate is the deliberately isolated FFI exception to Matrix's
`unsafe_code = "deny"` policy. It links the same bundled
`libsqlite3-sys = 0.40` as SQLx and keeps all raw handles and callbacks
inside the crate. Hook installation is done while SQLx's worker is paused
by its locked handle. No callback exports SQL parameter values, allocates
summary strings, takes a Rust mutex, or logs through tracing.

The main pool's observer has a separate holder slot and weak connection
registry. The holder seqlock publishes the immutable cell index: the
SQL fingerprint remains the direct SQL hash, but identical templates can
carry different origin labels, so the index avoids attributing a holder to
the first label ever seen for that fingerprint. A bounded retired-connection queue preserves final observations
until the next drain, including close-time rollback, without keeping closed
connections alive indefinitely. A pool-scoped sampler ends when the owning
storage is dropped. The guard closes a fallback connection if restoration
is abandoned.

Store prepared queries (including QueryBuilder results) and explicit
transaction begin/commit/rollback use the common store observed_sql facade.
Driver errors are inspected before anyhow conversion, so ordinary contextual
error chains cannot hide a busy snapshot. The migration runner also walks
its error source chain. A per-execution tracing scope carries a timeout
marker to the SQLite worker; a code 5 is counted as busy only when the marker
proves no handler timeout was observed. Code 517 is counted independently. Driver errors are emitted as
explicitly process-wide metrics, separate from pool-local handler timeouts. Test scopes
use isolated counters, and pool drains never consume process counters.
Without the OriginLayer (e.g. an embedding that replaces the Controller
subscriber), code 5 is deliberately left unclassified rather than double
counted. Implicit SQLx cleanup/rollback and internal driver statements
outside these boundaries do not surface driver errors to us.

The holder slot publishes fixed summary/origin bytes under the same
seqlock, so waiter records retain attribution after the holder closes and
its connection is drained. Histogram drains use coherent cumulative
snapshots and delta baselines; a contested read defers rather than losing
samples. SQLx configuration retains its normal slow logger; the Controller
stderr filter suppresses slow records only on workers that have successfully
executed a traced observed statement.

The local histograms are delta observations, with approximate bucket-upper
percentiles. The aggregate retains a threshold-crossing count inside each
coherent histogram snapshot. Pool marker intervals are complete only when
all scheduled drains and covered sampler seconds are present; the overview
reports gaps and does not infer coverage from unrelated retained logs. Empty finite bins are coalesced only at OTLP
serialization, retaining occupied upper bounds and the overflow bucket. A global distribution
includes its detail distributions; the CLI excludes detail only when its matching
interval and resource global point is present. Otherwise it reports partial
coverage. Daily and minute admission reservations are serialized with a
per-directory lock and atomically persisted in the
local evidence directory before emission; an interrupted reservation can
only reduce remaining allowance. Per-fingerprint and outlier traffic can be lost when
their bounded tables/queues fill or local logging rejects submissions.
