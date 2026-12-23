---
description: Original Matrix architecture route with canonical Living Spec links.
---

# cowboy — design

This is the historical design route. [Matrix Living Specs](specs/README.md) own current requirements; [documentation index](docs/INDEX.md) leads to guides and operational evidence.

## 1. Goal

[req-4p2k7a](specs/architecture/platform-topology.md#req-4p2k7a-one-service-endpoint-separate-execution-lifetimes), [req-6m3v9a](specs/domains/provider-contracts.md#req-6m3v9a-provider-agnostic-host-cr-1-cr-2).

## 2. Transport decision — ACP

[req-v8hqq5](specs/domains/execution/turns-steering-and-recovery.md#req-v8hqq5-advertise-only-implemented-acp-client-capabilities), [req-t8gvbq](specs/domains/execution/turns-steering-and-recovery.md#req-t8gvbq-elicitation-uses-the-shared-permission-channel), [req-bmzax7](specs/domains/execution/turns-steering-and-recovery.md#req-bmzax7-prompt-suggestions-are-live-advice-never-submitted-work), [req-e10006](specs/domains/execution/turns-steering-and-recovery.md#req-e10006-native-identity-is-authoritative-on-resume), [req-e10007](specs/domains/execution/turns-steering-and-recovery.md#req-e10007-acp-v2-negotiation-and-insertion-reconciliation), [req-e1000g](specs/domains/execution/managed-calls-and-delegation.md#req-e1000g-child-lifecycle-is-independent-of-parent-presentation). [ACP transport guide](docs/architecture/01-acp-transport.md).

### Minimal client capabilities

[req-v8hqq5](specs/domains/execution/turns-steering-and-recovery.md#req-v8hqq5-advertise-only-implemented-acp-client-capabilities), [req-t8gvbq](specs/domains/execution/turns-steering-and-recovery.md#req-t8gvbq-elicitation-uses-the-shared-permission-channel), [req-bmzax7](specs/domains/execution/turns-steering-and-recovery.md#req-bmzax7-prompt-suggestions-are-live-advice-never-submitted-work).

## 3. Topology

[Platform topology](specs/architecture/platform-topology.md); [worker and Machine lifecycle](specs/domains/execution/worker-and-machine-lifecycle.md).

## 4. Provider abstraction (pluggable)

[Agent Provider contracts](specs/domains/provider-contracts.md); [Plugin releases](specs/domains/plugin-releases.md).

### Provider on-ramps (current reality)

[Provider contracts](specs/domains/provider-contracts.md); [versioned upgrade workflow](docs/upgrades/README.md).

## 5. Normalized session model (over the WebSocket)

[Client state synchronization](specs/domains/client-state-sync.md); [turns, steering and recovery](specs/domains/execution/turns-steering-and-recovery.md).

## 6. Storage

[Durable store and migration policy](specs/domains/durable-store.md); [session residency](specs/domains/execution/session-residency.md).

## 7. Daemon & lifetime (systemd)

[req-4p2k7h](specs/architecture/platform-releases.md#req-4p2k7h-reboot-convergence-is-a-product-invariant), [req-e10002](specs/domains/execution/worker-and-machine-lifecycle.md#req-e10002-placement-determines-execution-ownership), [req-e10003](specs/domains/execution/worker-and-machine-lifecycle.md#req-e10003-recover-only-proven-lost-lifetimes), [req-e10004](specs/domains/execution/worker-and-machine-lifecycle.md#req-e10004-idle-lifetime-convergence). [component releases](specs/architecture/platform-releases.md).

## 8. Frontend — one responsive web app

[Shell continuity](specs/ui/web/shell-continuity-and-perf.md); [Desktop layout](specs/ui/web/desktop-layout-and-controls.md); [composer, transcript and mobile](specs/ui/web/composer-transcript-and-mobile.md).

### vim — two layers (PC widths / physical keyboard only)

[Desktop keyboard ownership](specs/ui/web/desktop-cockpit-and-shortcuts.md); [current keyboard reference](web/src/desktop/FOCUS.md).

## 9. Security

[Product authentication and security](specs/domains/accounts/product-auth-and-security.md); [Provider account admission](specs/domains/accounts/provider-account-admission-and-acceptance.md).

## 10. Repo & build (columbus external project)

[Repository toolchain and release guide](AGENTS.md); [third-party build workflow](docs/third-party.md).

## 11. Build order (first vertical slice)

Historical section, not current product policy.

## Validation log

Historical section, not current product policy.

## 12. Open risks

Historical section, not current product policy.

## 13. Zed remote-development coexistence

[Code Review and owned buffers](specs/domains/code-workspace/code-and-buffers.md); [workspace placement](specs/domains/code-workspace/workspaces-and-artifacts.md).

## 13a. Coexistence via Zed ACP — cowboy as an external agent

[Code runtime contract](specs/domains/code-workspace/code-and-buffers.md); [Zed guide](docs/architecture/14-zed-code-provider.md).
