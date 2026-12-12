# Matrix Pi Anthropic API pinned to OVH with remote execution

## Goal

Owner request (2026-12-12): Matrix Pi gains an Anthropic API backend (owner's
Anthropic API key, never a subscription OAuth token) that runs exactly like
Claude Code on OVH: every Anthropic request leaves from OVH, nothing ever
falls back to another Machine, the key is never materialized anywhere else,
and the model believes it works on the execution Machine (Hawk or Falcon),
never that it runs on OVH. It follows the OpenAI remote mode already shipped
(Columbus `chg-ty9hns`, matrix-pi 0.4.x split execution) and `chg-dn35k8`
Decision 0 (Anthropic identity pin).

Non-goals: Claude subscription in Pi; changing Claude Code; any disguise of
the client to the vendor (requests identify as Matrix Pi through the official
API).

### Gaps at origin/main 1072f2edb

| Gap | Evidence |
|---|---|
| Session runtime placement checks `RuntimeRestrictions::check`/`allows`, which pass when no restriction is configured; only usage paths use the fail-closed `allows_vendor_request` | `src/project_placement.rs:55-95` |
| Portable credentials are delivered to every Machine where the Provider is installed, with no host-pin check | `components/machine/src/machine_plugins.rs` scoped auth apply; Service vault delivery |
| matrix-pi has no Anthropic provider path; its catalog already knows the `anthropic-messages` API shape | `packages/acp-adapter/src/{settings,catalog}.ts` (matrix-pi repo) |

## Decisions

Design review round 1: Neon High `call-hnkrg068` (2 critical, 3 high) and
round 2 `call-am4xkte6` (1 critical, 2 high) and round 3 `call-68gfyhzt`
(2 high, 1 resolved), folded in below.

### Matrix control plane

1. **Pinned vendor Provider, named accounts only.** `matrix-pi-anthropic`
   joins `PINNED_VENDOR_PROVIDERS` and a new list
   `NO_DEFAULT_ACCOUNT_PROVIDERS` that only refuses the default account (its
   creation, `api_provider_auth_commit` for the default account, and the
   default delivery branch). It does **not** join `NAMED_ONLY_PROVIDERS`,
   which also means Antigravity Service admission and account controls. For every Provider in `PINNED_VENDOR_PROVIDERS`, session runtime
   placement, managed-call and delegation placement and readiness, login,
   credential delivery, the delivery reconciler and its distribution report,
   usage and resets use `allows_vendor_request`: a missing
   `--provider-runtime-machine` restriction refuses everywhere. Claude Code
   and Antigravity keep their behaviour (they are restricted on this host;
   Antigravity's `hawk`/`falcon` entries keep native use there).
2. **Controller key custody.** The Anthropic API key is a portable secret
   (schema `anthropic-api-key-v1`, method `api-key`, `secret_input`,
   projection `ANTHROPIC_API_KEY`), entered once in the Web UI. The Controller
   seals and sends it only to Machines where `allows_vendor_request` holds:
   `delivery_allowed` is generalized from its Antigravity special case to every
   pinned vendor Provider and evaluated on every branch of
   `sealed_auth_envelope_for_machine`, and the reconciler reports off-pin
   Machines as `not_pinned`, never as pending. The Controller sends no
   per-Machine Wipe when a restriction narrows (the vault has no per-Machine
   Wipe and Machines reject a same-generation Wipe after Apply); removal from
   a Machine that is no longer pinned is the Machine's own job (Decision 3).
3. **Machine key custody (defense in depth, Machine release).** A compiled
   wire constant `MACHINE_PINNED_CUSTODY_PROVIDERS = ["matrix-pi-anthropic"]`
   (Antigravity and Claude Code are not in it, so their custody is unchanged)
   and a Device setting `auth.pinned_custody_allowed` (list of Provider ids,
   default empty, reload class `Live`, with a Machine watcher on live config
   changes) decide whether a Machine may hold that
   Provider's portable credentials. A Machine refuses `apply_scoped_auth` for
   such a Provider (installed or not installed, before writing any pending
   roll, replica or current pointer) unless its Device setting lists it; a
   `Wipe` action is always accepted. On start, and from the live-change watcher
   whenever the Device setting changes, it wipes (under the store's lifecycle
   and auth locks, across default and named account scopes) any replica and
   projection of such a Provider it is not allowed to hold,
   so narrowing custody is: remove the Provider from that Machine's Device
   setting. OVH
   sets `auth.pinned_custody_allowed = ["matrix-pi-anthropic"]`; Hawk and
   Falcon leave it empty.
4. **Placement.** Host configuration adds
   `--provider-runtime-machine matrix-pi-anthropic=ovh`. With the existing
   preference `*=@execution,*=ovh`, a Hawk or Falcon project runs Pi on OVH
   with split execution on the project Machine. The Plugin is installed on OVH
   only.
5. **Split execution is mandatory.** The Plugin's runtime declares
   `execution_required: true`. The Controller refuses to start a session,
   managed call or delegated session of such a Provider whose execution
   Machine equals its runtime Machine or that has no execution binding
   (`execution_target_required`), so nothing runs against OVH's own
   filesystem.
6. **Plugin `matrix-pi-anthropic`.** Same shape as `matrix-pi-openai`
   (adapter slot `matrix-pi`, `behavior.execution`, shared executor digest,
   `provider.execution-jsonrpc.v1`). Environment `MATRIX_PI_PROVIDERS=anthropic`,
   `MATRIX_PI_MODEL=anthropic/claude-opus-5-5`, `MATRIX_PI_REQUIRE_EXECUTION=1`.
   Presets `opus-medium` (default), `opus-high`, `sonnet-medium`, `haiku-low`,
   with model facts and evaluation targets per the model-intel audit.
   Mid-session effort and model changes follow `chg-ty9hns`.
7. **API key only, validated.** The `anthropic-api-key-v1` secret input
   accepts only keys of the Anthropic API form (`sk-ant-api` followed by a
   version and the key body) and rejects anything containing `sk-ant-oat`
   (subscription OAuth) with `anthropic_subscription_token_refused`.

### matrix-pi (repository `dravengarden/matrix-pi`)

8. **Anthropic provider.** `MATRIX_PI_PROVIDERS` accepts `anthropic`; the
   adapter reads `ANTHROPIC_API_KEY` from the projection, refuses to start if
   it is not an API-form key, and uses Pi's official Anthropic provider
   (`anthropic-messages`) with explicit prompt caching (`cache_control`
   breakpoints on the stable prefix), per-turn usage frames including cache
   read and write tokens, and the existing refusal and error frames.
9. **Egress gate (hard, before any byte leaves).** The adapter points Pi's
   Anthropic base URL at an adapter-owned loopback forwarder and is the only
   path to `https://api.anthropic.com`. For every request the forwarder:
   - requires the `x-api-key` header with an API-form key and refuses any
     `Authorization: Bearer`, any `sk-ant-oat` value, a `claude-cli` user
     agent, an `x-app: cli` header, `claude-code-*` or `oauth-*` beta flags, and
     a system prompt beginning "You are Claude Code";
   - refuses if the tool definitions, or the `system` field with its
     execution-Machine blocks removed, contain a runtime-host marker (the
     runtime hostname, the runtime home directory and Machine state directory
     paths, and the runtime's IP addresses, read at start). The removed blocks
     are the ones Matrix Pi fills only from the execution Machine
     (`<project_instructions>` and `<skills>`, i.e. its AGENTS.md, CLAUDE.md,
     SKILL.md and `.pi` prompt files). The extension, which hands the system
     prompt to Pi, reports to the adapter over the side channel the exact
     system prompt and the exact rendered target-derived substrings it
     contains (as rendered, e.g. the `<skills>` XML), and persists that list
     with the frozen prompt so a resumed session reports the same list. The
     forwarder refuses a request whose `system` differs from the reported
     prompt, then removes exactly the reported substrings before scanning.
     Message content (user text, tool results, project files) is not scanned,
     so target repository documents never block;
   - forwards only to `api.anthropic.com`, never another host.
   A refusal ends the turn with `runtime_identity_leak` or
   `anthropic_request_refused` and nothing is sent. Pi hooks are not relied on
   for blocking.
10. **No OVH identity in model context.** Under split execution the system
    prompt, tool descriptions and extension context describe only the
    execution Machine (cwd, OS and shell facts, hostname, paths, environment
    shown to tools); Pi's `agentDir`, context files and skills from the runtime
    host are not loaded (`--no-context-files`, `--no-skills`, Matrix-provided
    prompt only), and paths shown to the model are execution-side.
11. **No local start.** With `MATRIX_PI_REQUIRE_EXECUTION=1` the adapter
    refuses to start a session (before spawning Pi) when no execution
    descriptor is present, so OVH's local context is never assembled.

### Release and acceptance (planner)

12. Order: matrix-pi release → Matrix release with Decisions 1-3, 5 and 7
    (Controller and Machine) → OVH Device setting
    `auth.pinned_custody_allowed` → Plugin publish and install on OVH only →
    Hawk host restriction (Decision 4) → owner enters the API key once.
13. Acceptance with cheap prompts on `sonnet-medium`: OVH→Hawk and
    OVH→Falcon sessions report the execution Machine's hostname and cwd;
    writes land only on the target; the OVH Pi process connects only to
    `api.anthropic.com`; no replica exists on Hawk or Falcon and a forced
    delivery to Hawk is refused by the Machine; a session without a
    restriction (test Controller) and a colocated session are refused; an
    `sk-ant-oat` value is refused at input and by the forwarder; the
    forwarder's leak check passes on live requests.

## Delta

### ADDED req-pa7k01: Pinned vendor Providers fail closed on every placement path

In `specs/domains/provider-contracts.md`: for every Provider in
`PINNED_VENDOR_PROVIDERS`, runtime placement, managed-call and delegation
placement, readiness, login, credential delivery, usage and resets require
`allows_vendor_request`; without a configured restriction they are refused.

- Verified-by: manual:planned — test:src/project_placement.rs::pinned_vendor_runtime_placement_fails_closed
- Verified-by: manual:planned — test:components/server-runtime/src/server/session_placement_tests.rs::matrix_pi_anthropic_runs_only_on_the_pinned_machine

### ADDED req-pa7k02: Pinned Provider credentials exist only on the pinned Machine

In `specs/domains/accounts/provider-accounts-and-isolation.md`: the Service
seals and delivers a portable credential of a pinned vendor Provider only
where `allows_vendor_request` holds, on every delivery branch; a Machine
holds credentials of a `MACHINE_PINNED_CUSTODY_PROVIDERS` Provider only when
its live Device setting `auth.pinned_custody_allowed` names it, refusing apply
before any write, always accepting `Wipe`, and wiping disallowed replicas on
start and on every change of that setting; subscription OAuth tokens are refused for
`anthropic-api-key-v1`.

- Verified-by: manual:planned — test:components/server-accounts/src/server/helpers.rs::pinned_provider_envelope_only_for_pinned_machines
- Verified-by: manual:planned — test:components/machine/src/machine_plugins.rs::pinned_custody_apply_refused_before_write_wipe_accepted_and_wiped_on_start
- Verified-by: manual:planned — test:components/server-accounts/src/server/provider_accounts/portable.rs::anthropic_api_key_form_required_and_oauth_refused

### ADDED req-pa7k03: Pinned split-only Providers never run colocated

In `specs/domains/provider-contracts.md`: a Provider whose runtime declares
`execution_required` starts sessions, managed calls and delegated sessions
only with an execution binding to a Machine other than its runtime Machine.

- Verified-by: manual:planned — test:components/server-runtime/src/server/session_placement_tests.rs::execution_required_provider_refuses_colocated_and_unbound

## Verification

- Verified-by: manual:Acceptance in Decision 11 recorded with this change (OVH→Hawk, OVH→Falcon, no off-pin replica, refusal without restriction, leak guard on a live request)
- Verified-by: check:check-compact
