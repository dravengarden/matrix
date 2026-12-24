# Antigravity restricted-role supervision on Linux

This design covers t5 of the [remaining execution plan](phase2-remaining-execution-plan.md#t5--linux-r3-3-supervisor-design-322-docs-only) and the admission contract in [Phase 2 §3](phase2-antigravity-direct-tasks-acpv2-plan.md#3-phase-22a--antigravity-direct-native-mode-on-linux-workshop--attic-first--agy-1522).
The host privilege mechanism is pending owner selection. All new restricted
roles remain closed pending runtime acceptance. The existing Studio
split-execution placement and concurrency policy remain in force. The owner’s
Option 2A exception for own-account access applies only to interactive
writable direct-native sessions on approved development hosts. Sibling
accounts, other Providers, host state and out-of-unit launches remain outside
that exception.

## Starting point

Antigravity 0.2.44 retired `account_sandbox_v1` and the
`cowboy-account-sandbox` daemon. The current user units and IPv4-only address
family restriction are the [deployed baseline](architecture/04-providers.md#colocated-direct-native-antigravity).
The [historical account design](antigravity-real-accounts-design.md#why-separate-os-identities)
records why same-user Landlock was insufficient and the earlier Studio
system-unit spike. Its [R3-3 profile](antigravity-real-accounts-design.md)
specified signal and abstract Unix-socket scopes, masked runtime directories
and IP denial with a narrow resolver exception. Landlock ABI 6 supplies both
scopes. Pathname Unix-socket controls require ABI 9. Mount visibility and
descriptor hygiene are therefore essential on ABI 7 and 8. The scopes
constrain outward operations and do not supply reciprocal host UID protection.
[Linux Landlock documentation](https://docs.kernel.org/userspace-api/landlock.html)

[`Containment`](../src/cgroup/containment.rs) supplies original-lifetime
identity and whole-tree stop semantics. Its delegated cgroup is a lifecycle
mechanism. The [background init](../components/machine/src/background_commands/init.rs)
demonstrates joining a group before namespace setup, fresh procfs, private
mounts, a pre-exec verification handshake and PID-1 reaping. Its UID mapping
preserves the host UID and its mount profile includes shared gate slots. Reuse
the lifecycle and readiness patterns with a role-specific security profile.
The [host isolation design](host-isolation-design.md) describes the
Machine/operator separation and the risk of treating a shared agent UID as
authority to spawn. The currently enrolled account and its native login are
Machine-local.

## Supervisor contract

- **Request and identity.** The trusted Machine broker resolves the signed
  Provider profile and exact launch mode, account, auth and Provider
  generations, role, workspace binding/incarnation, and current admission
  fence. A restricted request also carries its effective tool policy and
  unique launch identity. Reject missing, stale or mismatched input before
  credential access. For colocated sessions resolve only the finalized §3.4
  binding and independently attest the live launch. The supervisor accepts
  typed operations from the Machine through a private authenticated channel.
  The Machine caller must have a distinct service identity or an
  equivalently protected capability unavailable to agent processes. A request
  cannot supply raw unit properties, paths, commands, environment, executable
  descriptors or arbitrary credentials. Resolve the fixed signed runtime and
  profile in trusted code.
- **Ownership and policy.** Separate the Machine/control, account credential,
  and tool execution identities. Keep account homes private to their
  credential identities, and isolate mutually untrusted launches and children
  even when they share an account. Give the runtime only the intended
  launch-specific state and scratch. Keep hook code/configuration, policy,
  admission records and endpoint registry outside all agent-writable trees.
  Verify immutable policy before release. Supply a closed environment and
  minimal executable closure. Keep account home contents and tokens under
  vendor custody in the account's existing `native/home` contract. Any
  physical identity migration of existing homes requires its own reviewed
  cutover. Session and child state carry no credential copies, links or mounts.
- **Own credentials.** The credential-bearing component may access its
  enrolled home. A tool must have neither that access nor an IPC operation
  that reads the home or turns the credential holder into a general-purpose
  deputy. If native file operations execute in the credential-bearing
  `agy` process, filesystem controls on that process cannot grant the vendor
  token lookup while withholding the same lookup from an in-process tool.
  The same applies to a credential service reachable by that tool through the
  vendor's identity. Require a vendor-enforced tool/credential split or an
  immutable native-tool disable proven with hooks absent and a separate
  mediated executor. Otherwise refuse the role. The
  1.5.22 preflight
  showed a native read of a same-home dummy file and a signed-out HOME-based
  token lookup. The live credential backend and any immutable tool disable
  remain open.
- **Mounts.** Assemble a private, allowlisted root with read-only runtime
  inputs, private `/tmp` and minimal devices and procfs. Exclude host homes,
  state and runtime trees, mount-control interfaces and host credential stores
  except for the credential holder's own vendor home. Resolve mount sources
  from trusted directory handles with bounded symlink and mount traversal.
  Exclude extra writable aliases, nested mounts and external Git metadata;
  separately scope any required Git metadata. In split execution the
  credential process receives no workspace and the Target relay applies its
  own role policy. The remote or colocated read-only executor sees only its
  bound worktree read-only at `/workspace` (for system units,
  `BindReadOnlyPaths=<worktree>:/workspace`). A writable role receives only
  its authorized worktree with the required write access. Under mediation
  that permission lives in the tool executor. Verify effective mount flags
  and propagation before the process can work.
- **IPC and processes.** Mask `/run`, `/var/run`, per-user buses,
  systemd and Nix sockets, and Matrix control endpoints. Export only an
  authenticated per-launch bridge where needed, preferably through dedicated
  pipes or a connected private descriptor. A pathname bridge requires a
  private mount, peer verification and launch/role binding. Close inherited
  FDs except for the explicitly scoped channels, including inherited network
  sockets, directory handles and namespace FDs. Reject unexpected descriptor
  passing. Use private PID and IPC namespaces, a fresh procfs, no controlling
  TTY, no privileges gained on exec, no ambient capabilities and a policy
  preventing new namespaces, ptrace across the boundary and membership
  changes. Apply both Landlock scopes before running model-controlled code.
  Verify that tools cannot ask a host service to fork for them. A separate host
  UID and private parent directories also protect against same-host peers
  reaching inward.
- **Egress.** Enforce IPv4-only on each component that opens Internet
  sockets, including a proxy or relay. Deny host addresses (all interfaces,
  including public and overlay addresses), loopback, private and shared
  address space, link-local and multicast, including destinations reached by
  proxy or resolver redirection. The historical `127.0.0.53/32` exception
  applies only where the host resolver is used. Expose only the required
  resolver route and verify it serves DNS, rather than broadly granting
  loopback or host sockets. A private namespace design can resolve through
  its broker and expose no host stub. Authorize required provider endpoints
  and the enrolled account's egress route, including Studio requirements. An IP
  filter alone cannot enforce DNS names or distinguish services on a shared IP.
  A proxy must validate the final resolved destination at connection time,
  including re-resolution and redirects, with no generic forwarding or
  host-network fallback. Account for IPv6, mapped IPv4, TCP and UDP, inherited
  sockets and the network privileges of descendants. Fence or refresh on
  network policy changes. Verify enforcement from inside the real launch and
  at the actual outbound socket owner. Refuse startup when attachment, route,
  endpoint policy or the pre-exec checks are unknown.
- **Lifecycle.** Record launch intent and reserve serialized account ownership
  durably before spawn. Gate dispatch on live attestation for the exact
  boot, unit/cgroup, process lifetime, namespaces, mounts and profile.
  Keep privileged operations bound to that record. Use an external
  whole-tree stop and confirm exit before releasing the identity, credential
  reservation, grants or storage ownership. On broker restart reconcile the
  original intent and lifetime. Unknown exit retains the reservation.
  A proven Machine reboot closes the old process lifetime. Serialize every
  credential owner where required by §3.8, including login, logout and
  usage. Busy returns before waiting, and fences are released before stop or
  wait operations. A surviving background process retains its pin.

## Mechanism comparison

The tables distinguish capability from deployed evidence. Workshop was checked
locally (Linux 6.18.56, Landlock ABI 7, cgroup v2, systemd 260.2). Studio ABI 8
and the system-unit spike are historical observations from the account design.
Attic's running kernel, Landlock ABI and enforcement capabilities are
unverified here. No host has evidence for this exact supervisor profile.
Each matrix applies to both the credential and tool sides where present.

### A. System manager with a narrow privileged launcher

A small root service can own the system-manager API and construct exact
transient units from closed profiles. A polkit-based design requires an
equivalent trusted constructor and authorization boundary. A grant of generic
`StartTransientUnit`, including one relying only on a unit-name prefix,
leaves caller-controlled unit properties and is insufficient. Feed only
private per-launch channels to the child and verify isolation before exec.
Keep fixed users for persistent credential custody. DynamicUser can serve
ephemeral tool launches if all state access is grant-scoped and recycled UIDs
cannot inherit old files, descriptors or socket authority. DynamicUser for a
credential holder would require a separately verified persistent-state
ownership and custody design.

| Host | Landlock ABI | cgroup BPF egress | Mount isolation | Host UID separation | Signal and abstract-socket isolation |
| --- | --- | --- | --- | --- | --- |
| Workshop | 7 observed | Candidate, cgroup v2 observed. Attachment and traffic unverified | Private root and role binds proposed, unverified | Fixed users or ephemeral tool UIDs proposed, unverified | ABI 6 scopes supported by reported ABI. Runtime denial unverified |
| Studio | 8 historically | Historical address policy. Current attachment, traffic and enrolled route unverified | Historical dedicated-unit spike. Full profile unverified | Dedicated UID in spike. Current profile unverified | ABI 6 scopes supported by reported ABI. Current denial unverified |
| Attic | Unverified, require 6+ | Require usable cgroup v2 and BPF, unverified | Require private root and role binds, unverified | Require separate users, unverified | Require both scopes and runtime denial, unverified |

Systemd IP accounting/filtering support depends on the host and configuration.
Require attachment evidence and positive and negative controls. Inherited
sockets can escape the unit's address policy. Use address filtering on the
socket owner and a separate controlled egress path if endpoint enforcement
requires it. [systemd resource control](https://www.freedesktop.org/software/systemd/man/252/systemd.resource-control.html)

**Cost and host changes.** This adds a privileged surface to maintain.
NixOS needs the narrow launcher and authenticated Machine-only control access,
identity and state ownership setup, a bounded system slice outside
agent-controlled delegation, and enforceable BPF or a verified controlled
egress path. Check host and agent headroom when moving work into a system
slice, especially Studio's capped user subtree. Stage compatible callers and
recovery inputs before changing access. Measure cold spawn, plan switch and
child overhead.

### B. Unprivileged bubblewrap and a userspace egress proxy

Build a private root and PID/IPC/network namespaces before starting the
payload. Use a closed namespace with only the scoped proxy transport and
no ordinary host route. Bind the proxy's authority to the launch and enforce
its policy on the actual outbound connection. A user-namespace UID remap
using the Machine or agent's single host UID supplies no independent host
identity. Serving persistent account homes securely therefore requires
separate host identities established outside bubblewrap or verified delegated
UID/GID mappings with protected custody. Keep the supervisor and proxy
inaccessible to the outer agent UID.

| Host | Landlock ABI | cgroup BPF egress | Mount isolation | Host UID separation | Signal and abstract-socket isolation |
| --- | --- | --- | --- | --- | --- |
| Workshop | 7 observed | Proxy path instead of unit BPF. Namespace and proxy enforcement unverified | Candidate with allowed user namespaces and private binds, unverified | Single-ID setup fails requirement. Distinct mapping or caller UID unverified | ABI 6 scopes plus PID/network namespaces proposed. Runtime denial unverified |
| Studio | 8 historically | Proxy path instead of unit BPF. Enrolled route and traffic policy unverified | User namespace and role binds unverified | Single-ID setup fails requirement. Distinct mapping or caller UID unverified | ABI 6 scopes plus PID/network namespaces proposed. Runtime denial unverified |
| Attic | Unverified, require 6+ | Proxy path instead of unit BPF, unverified | User namespace and role binds unverified | Single-ID setup fails requirement. Distinct mapping or caller UID unverified | Require ABI 6 scopes and PID/network namespaces, unverified |

**Cost and host changes.** This shrinks the system-manager launch API at the
cost of a new proxy, namespace setup and identity mechanism. NixOS needs
pinned bubblewrap and proxy services, a verified unprivileged namespace policy,
host identities or delegated mappings (and their trusted setup), and a
protected supervisor/cleanup path. Confirm compatibility with vendor
transport and login across the proxy. Measure proxy and startup overhead.
[Bubblewrap upstream documentation](https://github.com/containers/bubblewrap)

### C. Option 2B-style mediation with native tools disabled

This is a tool/credential architecture. Run the credential holder without a
workspace or native tools and run scoped tools through a local Matrix relay.
The relay authorizes every operation against its launch, worktree and mode.
It must launch executors outside the credential identity and must enforce
its own process, IPC and egress boundary. An immutable native-tool disable is
a prerequisite when the vendor process can reach credentials. An ordinary
hook or same-UID relay falls short. This option needs a host mechanism such
as A or a completed B for both sides.

| Host | Landlock ABI | cgroup BPF egress | Mount isolation | Host UID separation | Signal and abstract-socket isolation |
| --- | --- | --- | --- | --- | --- |
| Workshop | 7 observed, scopes available to underlying launcher | Mediation supplies none. Underlying filter or proxy unverified | No workspace in credential unit. Relay role binds require verified launcher | Requires separate host identities. Same-UID mediation fails | Requires both scopes and closed namespaces from launcher, unverified |
| Studio | 8 historically, scopes available to underlying launcher | Mediation supplies none. Filter or proxy and Studio route unverified | Existing split placement. New full mount profile unverified | Requires separate host identities. Historical spike only | Requires both scopes and closed namespaces from launcher, unverified |
| Attic | Unverified, require 6+ | Mediation supplies none. Underlying filter or proxy unverified | Require absent credential-side workspace and verified relay binds | Requires separate host identities, unverified | Requires both scopes and closed namespaces from launcher, unverified |

**Cost and host changes.** This preserves colocated mediated tools at the cost
of native tool UX, with relay request and lifecycle overhead. NixOS needs the
chosen underlying launcher and partitioned relay identity and socket access.
Validate immutable vendor disablement, MCP transport and the relay's
effective-argument enforcement. Full mediation of writable interactive
sessions on approved development hosts would require changing the existing
Option 2A decision.

## Live transition to plan mode (§3.3)

1. Fence new work at the broker, increment the mode generation, revoke
   pending approvals and cancel or drain writable native work. Reject
   mutators immediately without owner prompts. Fence detached work and child
   launch admission under the same transition. Treat autonomous vendor
   continuation as part of the predecessor tree.
2. Confirm exact predecessor tree exit before transferring any serialized
   reservation. Start a new `managed-read-only` worker through the supervisor
   with the finalized worktree mounted read-only. Reopen only the same
   authorized session/conversation binding, preserving the shared-home UUID
   ownership and purge contract. Confirm the effective read-only profile,
   route and session readiness before acknowledging plan. Keep the proxy's
   hook state fail-closed throughout switching.
3. If independent confinement, safe conversation reopening or confirmed
   predecessor exit fails, refuse the switch. A stopped predecessor leaves
   the session stopped or unavailable until a fresh authorized launch.
   An uncertain predecessor retains its fence and reservation.
   A reconnect or stale acknowledgement cannot grant writable dispatch.
4. For any native effect, consume a single grant atomically at a verified
   final enforcement point. Bind it to authenticated tool name, unique
   invocation ID, owner epoch, turn, canonical final arguments digest and
   mode generation. The preflight observed original arguments in the ACP
   permission request and overwritten arguments at execution. Keep an
   operation mediated through the facade or deny it when the final effect
   cannot be bound immutably.

## Separately confined Tier A and Tier B children (§3.5)

Derive both axes from the trusted Tier A definition or Tier B
`SubagentLaunchPolicy`. Block and hide vendor `invoke_subagent`, `swarm`
and `run_workflow`. Give each admitted child its own process boundary and
bridge authorization. The writable parent has no channel to relax a child's
profile. Apply this matrix independently to each tier.

| Write | MCP | Workspace at tool executor | MCP channel |
| --- | --- | --- | --- |
| On | On | Writable under the applicable trust policy | Full permitted channel |
| On | Off | Writable under the applicable trust policy | Disabled |
| Off | On | Read-only, with full R3-3 confinement | Read-only filtered, including downstream effects |
| Off | Off | Read-only, with full R3-3 confinement | Disabled |

A native writable child receives no interactive own-token exception. Use a
credential-separated execution arrangement or reject the launch. Before
Tier A spawn allocate a distinct `child_launch_id`, non-credential state,
ownership and cleanup record, parent session/turn ownership and broker pin.
Never reuse the parent's storage lock. Stop Tier A with its owning turn and
retain its pin until whole-tree exit is confirmed. Tier B retains the durable
child session binding and incarnation, using its authorized shared or branch
workspace with the child's mount policy. Apply the child profile on start,
send and recovery. Confirm stop against the child's own lifetime.

Under serialized admission, refuse any child requiring a second credential
owner before waiting or creating work. This includes same-account Tier B
start/send and competing managed calls. A read-only Tier A child cannot run
inside a writable parent's process. Report unavailable confinement whenever
no independent launch can satisfy both account admission and the child's
profile.

## Evidence and admission

Record host/kernel/systemd, launcher and Provider digests, Landlock ABI,
cgroup and BPF or proxy evidence, namespaces, mount source/incarnation and
flags, outer and inner UIDs, role, hook variant, account class, exact launch
identity and observed outcome. Use controlled witnesses and allowed
operations as positive controls so missing services, executables or paths
cannot count as denial. Record postconditions and redacted traces without
actual credential contents. Repeat on each proposed Linux host using its
effective profile.

| Gate | Evidence possible with synthetic fixtures and no dedicated account | Dedicated/disposable account acceptance |
| --- | --- | --- |
| A1 | Test each restricted profile with hooks deliberately disabled, in both Rust and JS hook builds. Cover split execution, remote and colocated managed read-only, and both read-only child tiers. Check denial of protected host and sibling-account files, synthetic own-token access from the tool identity, workspace writes and aliases, mutation of policy, pathname and abstract sockets, signals, out-of-unit launches, and host/private/loopback egress with positive resolver and permitted-route controls. Check the writable interactive profile separately for sibling accounts, other Provider credentials, host state and out-of-unit launch denial. | Repeat with the exact integrated vendor launcher and live credential backend. Prove hook-disabled denial of own credentials from the tool surface, including any vendor keyring path. Prove successful permitted login/model traffic and correct account route with credentials redacted. A dummy token tests the boundary, while P4 still requires live login/logout and backend evidence. |
| A2 | Exercise concurrent identical calls with two single-use grants, replay and stale mode/epoch refusal, and final-argument mismatch. Check successful switch after old-tree exit and read-only attestation, switch refusal with missing confinement or unknown exit, and first post-switch invocation with deliberately missing hook. Test all four rows for each tier, including hook-disabled writes in a colocated read-only Tier B child, MCP effect filtering, separate storage and cleanup, and serialization refusal before work is created. | Repeat with real signed-in sessions and exact Provider/runtime. Verify conversation continuity across the replacement and authenticated MCP/tool behavior for admitted combinations. Where serialization prevents a combination, demonstrate its refusal and use a permitted dedicated-account topology for the positive case before advertising support. |

Synthetic probes can falsify the design and validate kernel, supervisor and
broker mechanics. They cannot pass live A1/A2 admission by themselves.
[Phase 2 §3.8](phase2-antigravity-direct-tasks-acpv2-plan.md#38-single-account-development-and-admission)
and the [dedicated-account and soak requirements](requirements.md) still
govern rollout. Keep new admission and the Studio 1.5.22 upgrade closed pending
applicable evidence. Concurrent sessions plus usage across actual refresh are
required before relaxing proposed serialization.

## Owner decision required

Recommend **A with a dedicated narrow root service, fixed per-account
credential users and separate tool identities**. It provides a direct host
identity boundary, trusted mount and network setup before exec, and
system-manager ownership of the whole tree. The Studio spike gives limited
precedent for the unit mechanics. Its privilege is concentrated in a typed
launcher that can be reviewed. B needs a separate solution for host UID
separation and adds a proxy. C remains the mediated path for own-token
separation if immutable vendor tool disablement is established, and still
needs a host supervisor. This recommendation leaves the mechanism undecided.

Open questions for the decision and acceptance work include:

- Which service identity or protected channel can authorize the Workshop,
  Studio and Attic Machine brokers without granting the agent UID launch
  authority? Which persistent ownership and recovery scheme should handle
  existing vendor homes and transient tool UIDs?
- What do Attic's running kernel and service policy support? Can each host
  attach and enforce the required egress policy on the real socket owners?
  Which resolver and provider endpoints are needed on each enrolled route?
- Can the exact `agy 1.5.22` build enforce a native-tool disable or split tool
  credentials without hooks? Which backend does it use under the intended
  launch environment? Can a separately confined worker safely reopen the
  original conversation after draining the predecessor?
- Which dedicated-account topology can exercise all admissible child cases
  and capture live refresh evidence without weakening serialized admission?
