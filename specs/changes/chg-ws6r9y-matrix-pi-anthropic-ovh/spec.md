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

### Matrix control plane

1. **Pinned vendor Provider.** `matrix-pi-anthropic` joins
   `PINNED_VENDOR_PROVIDERS`. For every Provider in that list, session runtime
   placement, managed-call and delegation placement, readiness, login,
   credential delivery, usage and resets use `allows_vendor_request`: a missing
   `--provider-runtime-machine` restriction refuses everywhere. (Claude Code
   and Antigravity keep their behaviour: they are already restricted on this
   host, and Antigravity's `hawk`/`falcon` entries keep native use there.)
2. **Key custody.** The Anthropic API key is a portable secret (schema
   `anthropic-api-key-v1`, method `api-key`, `secret_input`, projection
   `ANTHROPIC_API_KEY`), but the Controller delivers it, and a Machine accepts
   an apply of it, only where `allows_vendor_request` holds for
   `matrix-pi-anthropic`. A Machine refuses to materialize, replicate, refresh
   or keep a replica for a pinned Provider on a Machine the host does not
   name, and wipes any such replica it finds. The key is entered once in the
   Web UI (any device) and stored in the Service vault as today.
3. **Placement.** Host configuration adds
   `--provider-runtime-machine matrix-pi-anthropic=ovh`. With the existing
   preference `*=@execution,*=ovh`, a session for a Hawk or Falcon project
   runs Pi on OVH with split execution on the project Machine; `@execution`
   never wins for this Provider because the restriction filters candidates
   first. The Plugin is installed on OVH only.
4. **Plugin `matrix-pi-anthropic`.** Same shape as `matrix-pi-openai`
   (adapter slot `matrix-pi`, `behavior.execution` with the shared executor
   digest, `provider.execution-jsonrpc.v1`). Environment
   `MATRIX_PI_PROVIDERS=anthropic`, `MATRIX_PI_MODEL=anthropic/claude-opus-5-5`.
   Presets: `opus-medium` (default), `opus-high`, `sonnet-medium`,
   `haiku-low`; model facts and evaluation targets added to `models/` per the
   model-intel audit. Effort and model changes mid-session follow `chg-ty9hns`
   (effort keeps the prefix; model change warns).
5. **Gates.** Model gates apply unchanged (Fable is not offered by this
   Plugin).

### matrix-pi (repository `dravengarden/matrix-pi`)

6. **Anthropic provider.** `MATRIX_PI_PROVIDERS` accepts `anthropic`; the
   adapter reads `ANTHROPIC_API_KEY` from the projection and uses Pi's
   official Anthropic provider (`anthropic-messages`) with explicit prompt
   caching (`cache_control` breakpoints on the stable prefix, as the OpenAI
   path does with `prompt_cache_breakpoint`), per-turn usage frames including
   cache read/write tokens, and the existing refusal and error frames.
7. **No OVH identity in model context.** Under split execution, everything
   the model can see describes the execution Machine: cwd, OS and shell facts,
   hostname, home and project paths, environment shown to tools, AGENTS.md
   and skill paths, and tool output. The adapter never exposes the runtime
   host (OVH hostname `vps-b5bef6a4`, `/home/ubuntu`, the Machine state
   directory, OVH addresses, OVH timezone or locale) in the system prompt,
   tool descriptions or extension-provided context. The Pi `agentDir` and
   extension paths shown to the model are virtualized to execution-side or
   neutral paths.
8. **Leak guard.** A test-only Anthropic mock server captures every request
   body and header the adapter sends in a split-execution session and fails
   if any configured runtime-host marker (hostname, home, state dir, runtime
   IPs) appears; the adapter also checks the assembled system prompt against
   the same markers at session start and refuses to start
   (`runtime_identity_leak`) rather than send it.
9. **No local fallback.** With the Anthropic provider, the adapter refuses to
   run tools locally when no execution descriptor is present and the
   Plugin's environment declares remote execution required
   (`MATRIX_PI_REQUIRE_EXECUTION=1`, set by this Plugin), so a misplaced
   session fails instead of acting on OVH.

### Release and acceptance (planner)

10. Order: matrix-pi release (adapter version bump) → Matrix Controller
    release with Decisions 1-2 → Plugin publish and install on OVH only →
    Hawk host configuration with the restriction (Decision 3) → owner enters
    the Anthropic API key once.
11. Acceptance with Luna-cheap prompts on `sonnet-medium`: OVH→Hawk and
    OVH→Falcon sessions report the execution Machine's hostname and cwd;
    writes land only on the target; the OVH Pi process connects to
    `api.anthropic.com` from OVH; no replica of the key exists on Hawk or
    Falcon; a session created with the restriction removed (test Controller)
    is refused; the leak guard passes on the first live request captured in
    OVH debug logs.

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
delivers, and a Machine applies, refreshes or keeps, a portable credential of
a pinned vendor Provider only where `allows_vendor_request` holds; a Machine
wipes a replica of such a credential that the host does not pin there.

- Verified-by: manual:planned — test:components/machine/src/machine_plugins.rs::pinned_provider_replica_refused_and_wiped_off_pin

## Verification

- Verified-by: manual:Acceptance in Decision 11 recorded with this change (OVH→Hawk, OVH→Falcon, no off-pin replica, refusal without restriction, leak guard on a live request)
- Verified-by: check:check-compact
