---
type: guide
description: Matrix Cardea caller inventory, protocol ownership and evidence required for Wave 2 cutover.
---

# Cardea Wave 2 caller inventory

**Cutover is closed.** This document tracks Matrix's Cardea v4 Phase 2
Hybrid Post-Quantum Cryptography (`cardea-mldsa65-ed25519-v1`) + Operation
Catalog (`ActionV2` / `ReceiptV5`) implementation pinned against Cardea
`bb74850ac54ff0b2ee7fb2108ecdcf7fac655302` (`cardea-core`, `cardea-oidc-client`,
and `cardea-authorization`). No listed source revision proves a deployed
revision.

## Authoritative Matrix Principal & Operation Catalog

The active Matrix Principal in `https://cardea.stormbird.xyz` is:

- `principal_id`: `g3clAsGeK37ODVAlcKWPxQ`
- `key_generation`: `1`
- `capability_generation`: `4`
- `account_epoch`: `1`
- `audience`: `https://matrix.stormbird.xyz` (Core-derived environment: `production`)

Approved Operation Catalog (all `fulfillment: ["once"]`, `consume_ttl_secs: 120`;
every `digest` parameter is a 43-char unpadded base64url SHA-256 digest):

| Operation | Parameters | Matrix Owner |
| --- | --- | --- |
| `plugin.install` | `machine` (text <=128), `plugin` (text <=128), `version` (text <=128), `artifact_digest` (digest), `envelope_digest` (digest), `policy_digest` (digest) | `cardea_authorization/v4.rs` + `cardea_grant/v4.rs` |
| `preference.update` | `scope` (text <=64), `approval_digest` (digest) | `preferences/step_up.rs` |
| `blueprint.commit` | `plan_digest` (digest) | `admission_api/profiles.rs` + `preferences/step_up.rs` |
| `agent.replace` | `agent` (text <=128), `approval_digest` (digest) | `agents/replace.rs` + `preferences/step_up.rs` |
| `agent.patch` | `agent` (text <=128), `approval_digest` (digest) | `agents.rs`, `agents/policy.rs`, `agents/routes.rs` + `preferences/step_up.rs` |
| `deploy.activate` | `target_host_id` (text), `component_id` (text), `artifact_digest` (digest), `expected_current_digest` (text, digest or literal `initial`), `manifest_digest` (digest), `policy_revision` (text), `release_id` (text) | `server-auth/src/deploy_approval/receipt.rs` + `server-runtime/src/deploy_activator/` |

For `deploy.activate`, all seven parameters are required. Hash the exact artifact
bytes and the canonical JSON of the complete post-deploy manifest (sorted keys
and sorted unique capabilities). Use `initial` only for an empty target.
The version 2 authorize action uses the registered application as principal,
the registered audience, the intent ID as `idempotency_id`, and once-only
fulfillment. Omit resource, summary and pending seconds. The catalog sets
`consume_ttl_secs: 120`. User verification must be within 60 seconds of issuance.

## Callers and owners

Paths below are relative to the Matrix public origin or to Cardea
`https://cardea.stormbird.xyz` as indicated. The Matrix production origin is
`https://matrix.stormbird.xyz`. The transition origin
`https://cowboy.stormbird.xyz` needs its own exact registration. No wildcard,
host substitution or implicit callback alias is permitted for v4.
The two Matrix prefixes below are `/api/auth/providers/cardea` (scoped) and
`/api/auth/oidc` (compatibility). Register the exact configured callback only.
All rows without an explicit callback have none.

| Category and owner | Legacy entry, authority and effect | v4 Phase 2 boundary |
| --- | --- | --- |
| Provider · Controller product authentication | GET `{prefix}/launch` and `{prefix}/start`, GET or form POST `{prefix}/callback`. Registered client ID is the ID audience. Code, PKCE, state and nonce bind a configured subject to the local user and optional admin. Matrix issues the device-bound session. | Principal X (`cardea-mldsa65-ed25519-v1`) with `oidc.login` and `token.mint` for its bound HTTPS audience and `openid`. Use only `https://matrix.stormbird.xyz/api/auth/providers/cardea/callback` for production. `id_token` (`id+jwt`, <= 12,288 B) and `access_token` (`cardea-at+jwt`, <= 12,288 B, `cnf: { kid }` only — no `jkt`) are verified via `cardea-core::kernel_v4::hybrid` and introspected at `/v4/introspect`. |
| Provider · Controller passkey and session lifecycle | POST `{prefix}/passkey/{options,verify}` calls Cardea `/v1/consumer-passkey/{options,verify}`. Scoped POST `/backchannel-logout` under the provider prefix verifies logout and revokes local sessions and pending handoffs. Matrix `/api/auth/logout` may use the configured end-session endpoint and `/api/auth/logout/complete`. | No legacy passkey, logout token or provider logout endpoint in v4. Cardea owns sign-in UV. Matrix local logout remains available. |
| Agent · Controller human step-up | PUT `/api/preferences` or `/api/preferences/{scope}`, PUT `/api/agent-routes/{id}`, POST `/api/agents/{id}/replace`, PATCH `/api/agents/{id}`, POST `/api/agents/{id}/resources` and admission blueprint commits use fresh Cardea consumer passkey proof (`action: "begin" \| "confirm"`) where required. | Deny legacy consumer-passkey step-up (`begin`/`confirm`) in v4. Support v4 Phase 2 `v4_begin`/`v4_confirm` backed by `ActionV2` (`preference.update`, `blueprint.commit`, `agent.replace`, `agent.patch`), `ReceiptV5`, `/v4/actions/{id}/{status,consume,reconcile}`, and single-start durable fencing. Legacy config retains the legacy passkey path unchanged. |
| Agent · external Cardea operation requester | The separately enrolled Cardea agent profile uses the approved catalog and the [operation workflow](cardea-operations.md). Matrix checks requester, approver, local device revocation and operator eligibility. | No imported device grants. An independent agent X requires an explicit audience grant and separate evidence before enabling direct requests. Matrix signs its own app requests. |
| App · Controller Plugin installer | GET `/cardea/v1/capabilities`, POST `/cardea/v1/{prepare,request,execute,receipt}` for `plugin.install`, permission `cowboy.machine.plugin.install`. The backend obtains client credentials at `/oauth2/token` for `/v1/device-grant-exchanges` and `/v2/operations`. Matrix owns plan, grant and dispatch. Machine owns installation CAS. | Disable that adapter in v4. Submit `ActionV2` (`plugin.install`, `fulfillment: { mode: "once" }`, no `environment` field) via `POST /v4/actions`, poll/verify `ReceiptV5` (<= 24,576 B) via `/v4/actions/{id}/status`, and consume/reconcile via `/v4/actions/{id}/{consume,reconcile}`. Review binds signed release, Machine target and local policy. Preserve all local refusals. |
| App · Matrix Manager | macOS installer reads `/api/auth/status`, opens provider start, receives `xyz.stormbird.matrix.manager://auth/callback` and calls POST `{prefix}/native/exchange`. The client also recognizes schemes `xyz.stormbird.matrix` and `xyz.stormbird.cowboy.manager`. | Keep Matrix PKCE handoff only. Cardea redirects to the Controller HTTPS callback. No native X, Cardea key or direct token exchange. |
| App · native product shell | Apple and Android use remote browser-shell start, `{prefix}/native/{events,poll,cancel}` and `/api/auth/oidc/native/complete`. Bare `xyz.stormbird.matrix://` activates the app. | Preserve one-use Matrix handoff. Test cancellation, replay and browser return. No custom-scheme OIDC receiver in Tauri. |
| CLI · Matrix client | [Broker login](cardea-device-login.md) and refresh use GET and POST `/api/auth/device/cardea`, external `cardea auth login` and `cardea auth credential`. The Controller exchanges device evidence for a short-lived Matrix key-bound credential. | Disable legacy configuration, exchange and refresh in v4. No credential conversion or automatic browser retry. A new CLI X needs separate enrollment and evidence. Explicit Matrix browser login remains separate. |
| CLI · catalog author | `cowboy cardea catalog` emits an offline legacy proposal. Cardea CLI owns submission and human review. | No network authority. Exclude the proposal from v4 registration and execution. |
| `matrix-authentication` · Cardea package publisher and Matrix Plugin loader | Cardea `packages/matrix-authentication/{plugin,authentication,runtime.example}.json` v1.1.0 supplies data for `cardea`, manual approval, Ed25519 private client authentication, `openid`, `/oauth2/{par,authorize,token,jwks}` and the scoped production callback above. Example subject/account/admin is `draven`. The protected direct OIDC profile also supports the compatibility callback. | Keep the legacy descriptor separate. A versioned v4 registration must carry its own Hybrid PQC seed and AKP JWKS pins. Reject a mixed descriptor or two active Cardea identities. |

## Code and evidence owners

- Provider and CLI exchange trace through `components/server-auth/src/server/product_auth_api.rs`,
  its `oidc`, `devices` and `cardea_passkey` modules, `src/oidc.rs`,
  `src/oidc/cardea_v4.rs`, `src/oidc/cardea_v4/{login,review}.rs`,
  `src/oidc_consumer_passkey.rs`, `src/auth_plugins.rs` and `src/serve_args.rs`.
  The CLI broker and catalog live in `components/cli/src/client_auth_client.rs`,
  `cli.rs` and `cli/cardea.rs`.
- Human step-up enters `components/server-runtime/src/server/preferences/step_up.rs`
  via preferences, `admission_api/profiles.rs`, `agents.rs`, and
  `agents/{routes,policy,replace}.rs`. The installation path crosses
  `cardea_authorization.rs`, `cardea_authorization/v4.rs`, server-auth
  `cardea_grant.rs`, `cardea_grant/v4.rs`, and `operator_approval/installation.rs`.
- The host activator uses `components/server-runtime/src/deploy_activator/cardea_v4_client.rs`
  for signed `deploy.activate` consumption and reconciliation. Normal unprivileged
  Pack deployments and recovery to the last accepted release run offline.
- Store has no outbound Cardea client. `components/store/src/store/cardea_v4.rs`
  owns v4 login replay, assertion proof replay, and durable monotonic intent
  fencing (`cardea_v4_intents`). `components/store/src/store/cardea_operations.rs`
  owns legacy plan deduplication, claim, start, receipt and device checks.
  Never deserialize a v4 receipt as a stored legacy plan.

## Evidence required for each row

Deployment revision, actual client and X IDs, key fingerprints, exact audience
bindings, registered callbacks, enabled grants, deployment probes and owner
sign-off are **unverified for every row** until cutover evidence is attached.
Before switching, reconcile the inventory with owner registrations, pairings,
scheduled jobs, signed package versions, SDKs, OpenAPI, observed route counters
and the Cardea device-auth, authorization and app-integration skills.

1. Attach per-caller login, action or handoff results. Include denial, expiry,
   replay, revoke, unavailable services, wrong issuer, audience, key set,
   generation, `EdDSA` refusal, oversized token refusal, and cross-protocol
   attempts. Record only non-secret evidence.
2. Drain or cancel pending requests and disable old jobs. At the explicit
   switch invalidate old credentials, grants and sessions. Rollback requires
   separate routing and fresh authentication. Never transfer pending approvals.
3. Require positive v4 probes and independent revision heartbeats alongside
   Cardea's UTC hourly ingress counts by opaque client, route template and
   outcome. Include refusals and unknowns. Require 168 consecutive complete
   hours of zero legacy traffic per switched caller and route. Restart the
   window on any hit or gap. Preserve aggregate evidence and owner sign-off
   before advancing or retiring anything.

## Offline v4 Phase 2 setup and verification

Keep activation separate from testing. No flag is required for legacy mode.
The protected file passed to `--cardea-oidc-config` selects one protocol.
An existing v1 document may omit `protocol` or specify `legacy`. For v4 Phase 2
use the following closed shape instead. All placeholders require host
registration. Never add either file to a repository or put its contents in CLI
arguments.

```json
{
  "protocol": "v4",
  "origin": "https://cardea.stormbird.xyz",
  "issuer": "https://cardea.stormbird.xyz/oauth2/v4",
  "client_id": "g3clAsGeK37ODVAlcKWPxQ",
  "kid": "<43-char base64url Hybrid PQC key_id>",
  "public_key": "<2646-char base64url 1984-byte ML-DSA-65 + Ed25519 public key>",
  "client_private_key_file": "<absolute protected 64-byte Hybrid PQC seed path>",
  "account_epoch": 1,
  "key_generation": 1,
  "capability_generation": 4,
  "redirect_uri": "https://matrix.stormbird.xyz/api/auth/providers/cardea/callback",
  "subject": "<approved subject>",
  "account": "<local username>",
  "identity_audience": "https://matrix.stormbird.xyz",
  "action_audience": "https://matrix.stormbird.xyz",
  "id_jwks": {
    "uri": "https://cardea.stormbird.xyz/oauth2/v4/jwks",
    "kid": "<ID signing key_id>",
    "alg": "cardea-mldsa65-ed25519-v1",
    "pub": "<2646-char base64url ID public key>"
  },
  "access_jwks": {
    "uri": "https://cardea.stormbird.xyz/oauth2/v4/jwks/at",
    "kid": "<access signing key_id>",
    "alg": "cardea-mldsa65-ed25519-v1",
    "pub": "<2646-char base64url access public key>"
  },
  "receipt_jwks": {
    "uri": "https://cardea.stormbird.xyz/oauth2/v4/jwks/receipt",
    "kid": "<receipt signing key_id>",
    "alg": "cardea-mldsa65-ed25519-v1",
    "pub": "<2646-char base64url receipt public key>"
  }
}
```

- The private key file holds only the **64-byte Hybrid PQC seed** (`xi || sk_e`,
  encoded as 86-char unpadded base64url, 128-char hex, or 64 raw bytes;
  zeroized after loading). Matrix verifies `signing_key.key_id() == kid` and
  `B64.encode(signing_key.public_key()) == public_key` at startup.
- During rotation each pin can include one optional `retiring` member containing
  a complete AKP JWK (`kty`, `alg`, `pub`, `kid`, `use`). Both pinned keys must
  appear in the corresponding live JWKS, in either order. Remove the retiring
  pin before Cardea removes that key. Unpinned keys cannot verify signatures.
- Every JWKS pin must use `alg: "cardea-mldsa65-ed25519-v1"` (`kty: "AKP"`,
  `use: "sig"`). `EdDSA` and any other algorithm are rejected on startup, live
  JWKS refresh, tokens, and receipts. All JWKS pins and the Principal's own key
  must be pairwise disjoint across both ML-DSA-65 and Ed25519 components.
- The optional `environment` field, if present, must match Cardea Core's derived
  environment for `action_audience` (`production` for
  `https://matrix.stormbird.xyz`). `ActionV2` never carries an `environment`
  field on the wire.
- The optional `admin_account` maps an existing administrator.
- Both files must be private regular files (`0600`). Run
  `matrix cardea check --config /absolute/path` locally to check the profile
  and key consistency offline. The Service also checks its public origins and
  provider selections.

With `catalog_only` or CoreSecurity, pin the exact signed `cardea` release
(version and artifact digest) in the host activation file. Its login slot
must implement `login-oidc-v1`. Omit Cardea from the authentication file's
OIDC driver selections. The host supplies the renderer and the protected
v4 profile owns the protocol. A legacy driver selection alongside v4 fails
startup.

The same Principal X needs token introspection and action consumption for its
bound HTTPS audience (`https://matrix.stormbird.xyz`). Matrix never accepts an
incoming Cardea bearer as a product credential. Only a locally initiated code
exchange uses the paired `AccessTokenV5` (`cnf: { kid }` only — no `jkt`).
Legacy broker login, consumer passkeys, provider logout, and legacy v1/v2
operations are unavailable in v4.

Admin cookies issued through Cardea require their original issuer. A switch
to v4 also invalidates older admin cookies without provenance. Password
sessions issued with provenance remain valid across a switch.

### Installation & Step-Up API

In v4 mode an Agent API credential cannot authorize `plugins.install`.
An authenticated Matrix operator with a current Cardea v4 browser session
submits JSON to `POST /api/cardea/v4/install` (body cap 32 KiB) under the
normal Matrix origin and device checks. Send `intent_id` (fresh, unpadded
base64url of 16 random bytes), `machine`, `plugin`, `version` and `digest`.
Keep the same intent and fields on every retry. Matrix submits a typed
`ActionV2` (`operation: "plugin.install"`, `fulfillment: { mode: "once" }`,
parameters `{ machine, plugin, version, artifact_digest, envelope_digest,
policy_digest }`) to `POST /v4/actions` and returns the Cardea `request_id`.

For execution, submit those same fields with an `approval` object containing
either `{ "request_id": "..." }` (Matrix polls `POST /v4/actions/{id}/status`
and verifies the returned `ReceiptV5` up to 24,576 B) or
`{ "request_id": "...", "revision": R, "receipt": "<ReceiptV5 JWT>" }`.
Transfer signed receipts privately in the request body; never put them in
URLs, logs, saved intents, or browser displays. Submission alone cannot execute.
On retry after a transport failure during `/v4/actions/{id}/consume`, Matrix
calls `POST /v4/actions/{id}/reconcile`:

- If Cardea confirms `consumed: true` for the exact `intent_id`, `receipt_jti`,
  `approved_digest`, and expected revision (`R + 2`), Matrix admits execution
  locally without a second consume.
- If Cardea returns `{"consumed": false}`, Matrix re-polls
  `POST /v4/actions/{id}/status`, verifies the fresh hedged `ReceiptV5`
  matches the prepared `(receipt_jti, expected_revision, approved_digest)`,
  and retries `POST /v4/actions/{id}/consume`.

An inconclusive response, changed intent, expired deadline, or a started effect
without matching installer evidence leaves execution fenced. After a start,
reconcile with the installer journal under the same intent ID; no retry issues
another start.

Protected preference, blueprint, and agent mutations support the same v4 Phase 2
lifecycle via `step_up: { "action": "v4_begin", "intent_id": "..." }` and
`step_up: { "action": "v4_confirm", "intent_id": "...", "approval": { ... } }`,
mapping directly to `preference.update`, `blueprint.commit`, `agent.replace`,
and `agent.patch` in the approved catalog while keeping legacy consumer-passkey
step-up disabled in v4 mode and intact in legacy mode.

The web client learns the protocol from its ordinary `step_up: { "action":
"begin" }`: a v4 session answers `protocol: "v4"` and no `publicKey`. The client
then picks one 16-byte base64url intent ID, sends `v4_begin`, shows the returned
`review_url`, and repeats `v4_confirm` with `approval: { "request_id": "..." }`.
The reply stays `phase: "pending"` until the owner decides, and the confirm that
follows the approval saves the change; nothing is typed or confirmed again in
Matrix. When Cardea gives no answer (a transport
failure, `busy`, or a 5xx reply) at any step, the reply also stays pending and the next
confirm resumes from the journal with the same approval. `receipt` and `revision`
are optional hints. Project environment edits must send back `base` and
`plan_digest` from the first reply.

Matrix remembers for ten minutes which permission asked for a review. If that
permission changed, or a restart lost it, the approval is refused and the client
starts over with a new intent ID. A refusal after a lost reply does not prove
that nothing was saved, so the client asks the owner to reload and look.
