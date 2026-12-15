---
type: guide
description: Matrix Cardea caller inventory, protocol ownership and evidence required for Wave 2 cutover.
---

# Cardea Wave 2 caller inventory

**Cutover is closed.** This is a source inventory at Matrix
`b685676b0e4fa858be48a1effb7d6d333b5e37d8`. The compiled legacy SDK pin
is `71f12d90bd1b3212f11530cbd0c20086317a5976`. The proposed destination is
Cardea `b86a150170e23a9176e73045164ed5f6989b0bb2`, architecture
`vnext-migration.md` (req-nxm001 and req-nxm002), `vnext-kernel.md` and
`vnext-web.md`. No listed source revision proves a deployed revision.

## Callers and owners

Paths below are relative to the Matrix public origin or to Cardea
`https://cardea.stormbird.xyz` as indicated. The Matrix production origin is
`https://matrix.stormbird.xyz`. The transition origin
`https://cowboy.stormbird.xyz` needs its own exact registration. No wildcard,
host substitution or implicit callback alias is permitted for v4.
The two Matrix prefixes below are `/api/auth/providers/cardea` (scoped) and
`/api/auth/oidc` (compatibility). Register the exact configured callback only.
All rows without an explicit callback have none.

| Category and owner | Legacy entry, authority and effect | Proposed v4 boundary |
| --- | --- | --- |
| Provider · Controller product authentication | GET `{prefix}/launch` and `{prefix}/start`, GET or form POST `{prefix}/callback`. Registered client ID is the ID audience. Code, PKCE, state and nonce bind a configured subject to the local user and optional admin. Matrix issues the device-bound session. | App X with `oidc.login` and `token.mint` for its bound identity audience and `openid`. Use only `https://matrix.stormbird.xyz/api/auth/providers/cardea/callback` for the proposed production registration. ID audience is X.id. |
| Provider · Controller passkey and session lifecycle | POST `{prefix}/passkey/{options,verify}` calls Cardea `/v1/consumer-passkey/{options,verify}`. Scoped POST `/backchannel-logout` under the provider prefix verifies logout and revokes local sessions and pending handoffs. Matrix `/api/auth/logout` may use the configured end-session endpoint and `/api/auth/logout/complete`. | No legacy passkey, logout token or provider logout endpoint in v4. Cardea owns sign-in UV. Matrix local logout remains available. |
| Agent · Controller human step-up | PUT `/api/preferences` or `/api/preferences/{scope}`, PUT `/api/agent-routes/{id}`, POST `/api/agents/{id}/replace` and POST `/api/agents/{id}/resources` use fresh Cardea consumer passkey proof where required. The session owner approves a digest. Store writers check the change, actor and revision. | Deny legacy step-up in v4. Keep protected edits unavailable until each has a reviewed typed action and consumption test. An Agent is neither a human approver nor automatically a Principal. |
| Agent · external Cardea operation requester | The separately enrolled Cardea agent profile uses the approved catalog and the [operation workflow](cardea-operations.md). Matrix checks requester, approver, local device revocation and operator eligibility. | No imported device grants. An independent agent X requires an explicit audience grant and separate evidence before enabling direct requests. Matrix signs its own app requests. |
| App · Controller Plugin installer | GET `/cardea/v1/capabilities`, POST `/cardea/v1/{prepare,request,execute,receipt}` for `plugin.install`, permission `cowboy.machine.plugin.install`. The backend obtains client credentials at `/oauth2/token` for `/v1/device-grant-exchanges` and `/v2/operations`. Matrix owns plan, grant and dispatch. Machine owns installation CAS. | Disable that adapter in v4. Use `action.request` for the exact Matrix audience and `action.consume` only for the registered audience owner. Review binds signed release, target and preconditions. Preserve all local refusals. |
| App · Matrix Manager | macOS installer reads `/api/auth/status`, opens provider start, receives `xyz.stormbird.matrix.manager://auth/callback` and calls POST `{prefix}/native/exchange`. The client also recognizes schemes `xyz.stormbird.matrix` and `xyz.stormbird.cowboy.manager`. | Keep Matrix PKCE handoff only. Cardea redirects to the Controller HTTPS callback. No native X, Cardea key or direct token exchange. |
| App · native product shell | Apple and Android use remote browser-shell start, `{prefix}/native/{events,poll,cancel}` and `/api/auth/oidc/native/complete`. Bare `xyz.stormbird.matrix://` activates the app. | Preserve one-use Matrix handoff. Test cancellation, replay and browser return. No custom-scheme OIDC receiver in Tauri. |
| CLI · Matrix client | [Broker login](cardea-device-login.md) and refresh use GET and POST `/api/auth/device/cardea`, external `cardea auth login` and `cardea auth credential`. The Controller exchanges device evidence for a short-lived Matrix key-bound credential. | Disable legacy configuration, exchange and refresh in v4. No credential conversion or automatic browser retry. A new CLI X needs separate enrollment and evidence. Explicit Matrix browser login remains separate. |
| CLI · catalog author | `cowboy cardea catalog` emits an offline legacy proposal. Cardea CLI owns submission and human review. | No network authority. Exclude the proposal from v4 registration and execution. |
| `matrix-authentication` · Cardea package publisher and Matrix Plugin loader | Cardea `packages/matrix-authentication/{plugin,authentication,runtime.example}.json` v1.1.0 supplies data for `cardea`, manual approval, Ed25519 private client authentication, `openid`, `/oauth2/{par,authorize,token,jwks}` and the scoped production callback above. Example subject/account/admin is `draven`. The protected direct OIDC profile also supports the compatibility callback. | Keep the legacy descriptor separate. A versioned v4 registration must carry its own key and endpoint pins. Reject a mixed descriptor or two active Cardea identities. |

## Code and evidence owners

- Provider and CLI exchange trace through `components/server-auth/src/server/product_auth_api.rs`,
  its `oidc`, `devices` and `cardea_passkey` modules, `src/oidc.rs`,
  `src/oidc_consumer_passkey.rs`, `src/auth_plugins.rs` and `src/serve_args.rs`.
  The CLI broker and catalog live in `components/cli/src/client_auth_client.rs`,
  `cli.rs` and `cli/cardea.rs`.
- Agent writers enter `components/server-runtime/src/server/preferences/step_up.rs`
  via preferences and `agents/{routes,policy,replace}.rs`. The installation path
  crosses `cardea_authorization.rs`, server-auth `cardea_grant.rs` and
  `operator_approval/installation.rs`. No direct v3 HTTP route was found
  in the scoped Matrix sources. Check the external broker and SDK separately.
- Store has no outbound Cardea client. `components/store/src/store/cardea_operations.rs`
  owns plan deduplication, claim, start, receipt and device checks. Copy and
  storage contracts cover these tables. Agents, policy pins, preferences,
  Portolan and the change registry consume local approval state or references.
  Never deserialize a v4 receipt as a stored legacy plan.
- Native evidence comes from `apps/macos-installer/Sources/CowboyInstallerCore/CowboyServiceClient.swift`,
  its tests, `apps/native-shell/README.md` and `tauri/Info.ios.plist` in that app.
  Provider account OAuth, Machine enrollment and host delegation are separate.

## Evidence required for each row

Deployment revision, actual client and X IDs, key fingerprints, exact audience
bindings, registered callbacks, enabled grants, deployment probes and owner
sign-off are **unverified for every row**. Examples in source are insufficient.
Before switching, reconcile the inventory with owner registrations, pairings,
scheduled jobs, signed package versions, SDKs, OpenAPI, observed route counters
and the Cardea device-auth, authorization and app-integration skills. Resolve
unknowns. Test claimed exclusions with route refusal and absence of egress.

1. Attach per-caller login, action or handoff results. Include denial, expiry,
   replay, revoke, unavailable services, wrong issuer, audience, key set,
   generation and cross-protocol attempts. Record only non-secret evidence.
2. Drain or cancel pending requests and disable old jobs. At the explicit
   switch invalidate old credentials, grants and sessions. Rollback requires
   separate routing and fresh authentication. Never transfer pending approvals.
3. Require positive v4 probes and independent revision heartbeats alongside
   Cardea's UTC hourly ingress counts by opaque client, route template and
   outcome. Include refusals and unknowns. Require 168 consecutive complete
   hours of zero legacy traffic per switched caller and route. Restart the
   window on any hit or gap. Preserve aggregate evidence and owner sign-off
   before advancing or retiring anything.
