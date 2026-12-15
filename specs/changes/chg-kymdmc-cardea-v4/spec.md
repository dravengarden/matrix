# Isolate Matrix Cardea v4 login and action approval

## Context

Matrix currently uses a reserved Cardea provider for login, consumer passkeys,
CLI device evidence and Plugin operations. The [caller inventory](../../../docs/cardea-wave-2.md)
records affected owners, routes and outstanding evidence. Cardea revision
`b86a150170e23a9176e73045164ed5f6989b0bb2` defines the Wave 2 gate in
req-nxm001 and req-nxm002, Principal X in req-nxk002, and declarative review
in req-nxw003. This change authorizes implementation and offline testing only.
Production activation, registration, credential rotation and retirement remain
separate decisions.

## Options & Trade-offs

Extending the generic OIDC verifier would couple every provider to Cardea's
closed token profiles. Trying another verifier after an error would allow
downgrade. A separate adapter costs additional configuration and fixtures but
keeps the existing default and permits independent refusal tests. Use one
explicit startup selection for the reserved provider and its dependent routes.

## Decision & Invariants

- Server-auth owns signing, pinned transport, typed verification, one-use
  transactions and purpose-limited installation authority. Server-runtime
  builds the reviewed plan, obtains approval and revalidates local operator
  and Machine state. Store owns durable replay protection and effect admission.
  CLI exposes startup wiring and safe validation. No secret or raw token enters
  logs, configuration discovery, persistent intent records or the browser UI.
- Follow the actual Worker contract in `apps/cardea-worker/src/kernel_v4/oidc.rs`
  and `protocol.rs` and core `review_v4/records.rs`. ID JWKS is
  `/oauth2/v4/jwks`. There is no `/jwks/id` route. The facts commitment is
  `action_digest` plus independent `ui_digest`. Reject an alternative
  `facts_digest` field. Receipt key generation is `principal_generation`.
- Preserve req-a8k3sg and req-a8k3sh bounds and native handoffs. The Worker
  sends code and state. Pin the callback to its v4 transaction, provider and
  registered redirect, reject duplicate fields and enforce any returned
  issuer. Never infer a protocol from the callback or JWT.
- The existing startup wiring and generic verification live in
  `src/serve_args.rs`, `src/auth_plugins.rs` and `src/oidc.rs`. Coordinate
  changes outside the delegated components with their owners. New SQL tables
  require paired additive migrations and registration under req-6d2w4a.
  Keep existing SDK users on their legacy contract.

## Migration / Compatibility

Leave deployment defaults unchanged. A v4 profile disables legacy Cardea
login, consumer passkeys, device exchange, provider logout and operation
routes including cached pending work. Refuse unsupported step-up and CLI
broker flows. A successful login never authorizes an installation.
Before switching, prove every required flow or its exclusion, reconcile all
registrations and sign off per caller. Drain pending work, disable old jobs
and invalidate old sessions, credentials and grants at the switch. Rollback
also drains and reauthenticates. No conversion, translation, dual writes or
fallback. Require 168 complete consecutive hours of zero legacy traffic with
healthy probes and heartbeats before retirement. Hits or unknown coverage
restart the window.

## Delta

### ADDED req-kymd01: Cardea protocol selection

In platform configuration, default to legacy. Only explicit Service startup
wiring selects v4. Validate the app X ID, kid, private Ed25519 key reference,
expected generations and epoch, exact registered HTTPS callback, subject,
account, identity and action audiences, origin `https://cardea.stormbird.xyz`,
issuer under `/oauth2/v4` and disjoint ID, access and receipt JWKS pins.
Reject partial, ambiguous or mixed profiles and endpoint substitutions.
Keep key material and registration binding under host control. Expose no
remote writer for this trust configuration. Never contact v4 in legacy mode
or accept either profile's identities, assertions, tokens, grants, sessions
or approvals on the other profile's audiences.

- Verified-by: manual: Start with absent, legacy, valid v4, partial v4 and mixed settings and inspect route admission and captured destinations.

### ADDED req-kymd02: Cardea Principal and OIDC admission

In product authentication, sign fresh Ed25519 `cardea-assertion+jwt` proofs
binding X, kid, generations, epoch, method, exact URL, byte digest, bounded
times and unique jti. Disable redirects. For PAR and code exchange sign the
sorted RFC 3986 form including assertion type before appending the assertion
last. Require pushed openid code flow, S256, one-use state, nonce and
request URI. Send only client ID and request URI to authorization.

Require strict EdDSA, unique kid from the correct key set, exact issuer,
type, audience and validity for each closed profile. Reject duplicate or
unknown fields, key confusion and remote key references. Bind `id+jwt`
to X.id, allowed subject, nonce, auth_time, request ID and receipt jti.
Verify the paired PoP `cardea-at+jwt` against the identity audience, scope,
X subject, cnf thumbprint and kid, epoch and both generations. Require live
signed `/v4/introspect` for every access use. Never issue Matrix authority
from bearer presentation. Require fresh endpoint-bound holder proof and
durable replay admission for any resource request. Fail closed on uncertainty.

- Verified-by: manual: Exercise signed PAR through callback and exchange with independent ID and access keys, stale grants, replay and legacy rejection in both directions.

### ADDED req-kymd03: Cardea one-use installation approval

In product authentication, submit only closed version 4 `action.execute`
facts to `POST /v4/actions` with a Cardea-Assertion over the actual body.
Bind Principal, audience, environment, resource, idempotency ID and typed
parameters to one exact Plugin, version, artifact, envelope, Machine,
target revision and local policy. Reject changed retries. Hash RFC 8785
action bytes and canonical null UI independently with SHA-256 and unpadded
base64url. Obtain the signed receipt from the review response via an
authenticated operator submission bound to the pending request.

Recompute both digests locally. Verify `cardea-receipt+jwt` with receipt
keys only, exact issuer, subject, audience, Principal, generations, epoch,
kind, request, mode, approve decision, UV and issue times, expiry and jti.
Never treat submission, denial or an offline signature as effect admission.
Require online consumption and local installation authority restricted to
the reviewed intent. Preserve freeze, current membership, release trust,
device restrictions where applicable and Machine CAS through dispatch.

- Verified-by: manual: Exercise a reviewed install and refuse wrong keys, altered facts, denial, expiry, revoke, changed preconditions and duplicate dispatch.

### ADDED req-kymd04: Durable Cardea replay and effect admission

In durable store, isolate v4 records from legacy operations on both backends.
Atomically reject repeated login request IDs or receipt jtis and repeated
holder proof tuples (audience, X, jti) across restarts. Retain proof records
through max(exp, iat + 60) + 10 seconds. Journal request ID, unique receipt
jti, expected revision, intent ID and plan binding before signed
`/v4/review/{id}/consume`. Persist confirmed admission and deadline before
claiming a single effect start with current authorization and resource
version. Reuse the downstream idempotency key. Recover lost consumption
responses only through signed matching journal status. Reconcile ambiguous
starts against the effect ledger. Withhold execution on inconclusive status,
expired authority or unavailable storage.

- Verified-by: manual: Race concurrent consumers on SQLite and PostgreSQL and restart after prepare, consume and effect start to verify at most one dispatch.

## Verification

Use independent fixtures from Cardea's vNext identity integration for
canonical bytes, claims and endpoint behavior. Mutate issuer, audience, typ,
key set, nonce, scope, cnf, times, both generations, epoch, request and
receipt IDs, decision and digests individually. Cover inactive introspection,
offline failure, retry and recovery. Run pinned filtered Rust tests including
existing Cardea coverage in auth, runtime, CLI and store, Clippy, the full
compact gate, Vasco checks and whitespace checks on the integrated branch.
Record results separately from deployment evidence.
