# P8 Agent-first Settings and New Session

## Goal

Give desktop and mobile one resource navigation model and one session
creation flow after P5 chg-9p9rhz, P6 chg-0rd1gs and P7 chg-dnck8k.
Keep the existing writers, placement authority and Machine protocol.
Exclude new automation triggers, credential flows and worker migrations.

At dfa9616ce, `src/portolan/cards.rs` defines matrix.card.v1. The reader in
`components/server-agent-api/src/server/agent_api/query/ui.rs` requires an
owned session for POST /api/sessions/{id}/cards/query. New Session and
Settings must also work for a person with zero sessions.

## Delta

### ADDED req-v2p801: Organize Settings around authorized resources

Use these primary destinations in `web/src/settings/v4/DesktopSettingsCenter.tsx`
and `web/src/SettingsShell.tsx` with `web/src/MobileSettingsNavigation.tsx`.

| Destination | Content |
| --- | --- |
| Agents | Agent defaults, revisions, Replace Agent and Routes |
| Accounts | Identity groups, Credential actions and Entitlements |
| Skills & MCP | Skills, MCP Servers, Policy Profiles and Agent bindings |
| Machines & Placement | Machine availability, Workspace links and restrictions |
| Usage | Account and Agent metrics, Quota Pools and Status Bar choices |
| Automations | Existing definitions, revisions and approval state |

Preserve secondary settings including appearance, notifications, personal
account, upgrades, logs and shortcuts. Map old section keys and deep links
to the corresponding destination and focused control. Keep back navigation,
search, modal focus trapping, Escape, shortcut scope, touch targets and
focus restoration. Preserve unsaved fields on background refresh. Load only
the open section and keep its shell and scroll position during updates.

- Verified-by: manual:Traverse every destination by keyboard and touch, follow old links, edit during refresh and return to the originating control on desktop and mobile.

### ADDED req-v2p802: Share one authorized Card projection across surfaces

Use P4 req-v2q001 through req-v2q004 for resource facts and relationships.
The product families matrix.agent.*, matrix.account.* and matrix.machine.*
map to existing agent, account and machine kinds with kind:id refs.
Use route, runtime, identity, entitlement and workspace links. Add typed
skill, mcp_server, policy_profile and automation kinds plus bounded usage
summary facets from authorized projections only. Keep raw analytics outside
Cards under req-v2c010. Complete this work before enabling dependent sections. Register each in the shared
vocabulary, indexes, adapters and discovery. Keep the existing Card version
and resident MCP surface. No independent browser joins for eligibility,
quota, placement or authorization.

Add a person-only POST /api/cards/query for session-independent reads and
register its exact route as a product read in `components/server-auth/src/server/http_policy.rs`
(never falling through to `AdminOperator`). Retain `is_person()`, derive the
scoped Card profile from current enabled-user product permissions before and
after evaluation, and reuse the shared evaluator with authenticated service
and owner scope, equivalent cost limits per principal, permission filtering
before counts, private no-store responses and scoped cursors. Refuse
session-dependent reads without context. Never invent a session, select
another open session or mint an agent grant. Keep existing session reads
scoped to their owner. Load L0 pages, L1 on selection and L2 facets on demand.
Separate definition, visibility and live revisions. Discard stale responses on
owner or selection change. Clear hidden data immediately and respect
Retry-After.

Keep domain-specific form inputs and writes including `web/src/api/agents.ts`.
Reauthorize each mutation at its writer, compare expected revisions and
refresh affected Cards after receipt. Preserve drafts on conflict and show
the changed fields. An action hint grants no permission. On unsupported
Controller versions keep the complete legacy view. Never retry a denial
through a broader endpoint or combine inconsistent read models.

- Verified-by: manual:Compare UI and MCP projections under equivalent scope, test zero-session product user without admin cookie, restricted viewer, disabled user, automation caller, hidden refs, pagination, throttling, stale replies and denied writes with two owners.

### ADDED req-v2p803: Select Agent and Workspace and derive placement

Use AgentFields from `web/src/agents/AgentPicker.tsx` and the same selection
state across desktop `web/src/desktop/runConfig/NewSessionFormFields.tsx` and
mobile creation. Offer usable canonical Agents with authorized reasons for
disabled choices. Resolve historical variant_of selections compatibly.
Seed from valid saved project defaults. Require an explicit choice when a
saved binding becomes invalid. Keep optional model and effort overrides
subject to Agent policy. Remove separate remote-mode Agents and installation
selection from this flow. Preserve project shortcuts, arrow traversal, Enter
submission, Escape cancellation and IME composition.

Preview with the Controller's existing placement rules in `src/project_placement.rs`.
Resolve the Workspace Machine from the authorized project. Filter Runtime
installations by Agent pin, Backend, Credential custody, Workspace
policy, legacy restrictions and Vendor and Machine floors together. Apply
select_runtime in `components/server-runtime/src/server/session_api/creation_defaults.rs`
including Folder defaults and automatic_runtime_order. Prefer eligible candidates
with capacity. Retain the first full fallback or sole allowed unavailable
Machine for an admission explanation when applicable. Show both Machines and Colocated for equal IDs or Split
otherwise. Block submit with a reason and recovery action if no legal pair
exists. Never weaken a pin or silently switch Agent.

Send the selected agent_id, expected revision, Workspace and previewed pair
for server revalidation before effects. Reject changed inputs with a fresh
preview and require resubmission. Suppress double submission and reconcile
uncertain outcomes by operation ID. Web creation prepares or reuses only
the session-owned worktree from a freshly fetched remote default branch,
using committed HEAD only without remotes. Fail closed on fetch failure.
Keep direct API and ACP caller-owned workspace compatibility. Never rewrite
an existing worktree, session_agents snapshot or active placement.

- Verified-by: manual:Start Colocated and Split sessions by keyboard and touch. Race capacity loss, revision change, offline Machine and failed fetch. Check one creation per intent and unchanged active sessions.

## Verification

Render first-run, slow-network and reconnect flows on desktop and mobile.
Verify no dropped input or blank shell, including while a session streams.
Enable the new IA only after Card and placement capabilities are available.
Roll back Web atomically and hard-reload the PWA. Confirm existing worktrees,
workers, credential generations, keepers, MCP plans and pending actions survive.
