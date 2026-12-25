---
description: Canonical frontend performance budget pointers and machine-readable deterministic CI inventory.
---

# Frontend Performance Budgets & Enforcement Spec

The [frontend measurement and acceptance budgets](../specs/ui/web/performance-budgets.md) and [shell continuity and deterministic performance](../specs/ui/web/shell-continuity-and-perf.md) own the requirements. Numeric thresholds remain in [machine-readable budget contract](../contracts/frontend-performance-budgets.json). Monitor registration and capture procedures are in [frontend performance monitor](client-opentelemetry.md#frontend-performance-monitor). The CI tables below retain the existing parser interface; their invariant cells link to Living Specs.

## 1. Reference workload, tracks, and telemetry boundaries

[req-0nj8ry](../specs/ui/web/performance-budgets.md#req-0nj8ry-reference-workload-and-five-independent-acceptance-tracks), [req-qqtn73](../specs/ui/web/performance-budgets.md#req-qqtn73-zero-hot-path-cost-and-bounded-local-aggregate-evidence).

### 1.1 Reference workload (`N = 500` active sessions)

[req-0nj8ry](../specs/ui/web/performance-budgets.md#req-0nj8ry-reference-workload-and-five-independent-acceptance-tracks).

### 1.2 Five explicit verification tracks

[req-0nj8ry](../specs/ui/web/performance-budgets.md#req-0nj8ry-reference-workload-and-five-independent-acceptance-tracks).

### 1.3 Approved production telemetry boundaries

[req-9f6aka](../specs/ui/web/performance-budgets.md#req-9f6aka-only-eligible-aggregate-cohorts-produce-field-verdicts), [req-qqtn73](../specs/ui/web/performance-budgets.md#req-qqtn73-zero-hot-path-cost-and-bounded-local-aggregate-evidence), [req-30a54c](../specs/ui/web/shell-continuity-and-perf.md#req-30a54c-telemetry-callbacks-are-explicitly-bounded).

### 1.4 Zero-overhead collection & auto-rotation contract

[req-qqtn73](../specs/ui/web/performance-budgets.md#req-qqtn73-zero-hot-path-cost-and-bounded-local-aggregate-evidence).

## 2. Deterministic CI invariants (`ci-count` & `ci-static`)

[req-cwqqab](../specs/ui/web/performance-budgets.md#req-cwqqab-performance-policy-separates-deterministic-gates-release-evidence-and-triage), [req-wb8a13](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a13-static-performance-findings-require-exact-expiring-waivers).

### 2.1 Render amplification & DOM bounds (`ci-count`)

| ID | Canonical invariant | Enforcing Test |
| --- | --- | --- |
| `PERF-CI-01` | [req-wb8a11](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a11-sidebar-selection-and-row-memoization-isolate-updates) | `web/src/sessionTree.test.ts`, `web/src/sessions/SessionListRows.test.ts` |
| `PERF-CI-02` | [req-wb8a11](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a11-sidebar-selection-and-row-memoization-isolate-updates) | `web/src/sessions/SessionListRows.test.ts` |
| `PERF-CI-03` | [req-wb8a11](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a11-sidebar-selection-and-row-memoization-isolate-updates) | `web/src/sessions/SessionListRows.test.ts` |
| `PERF-CI-04` | [req-tdvf1a](../specs/ui/web/shell-continuity-and-perf.md#req-tdvf1a-idle-row-and-context-work-is-lazy-and-referentially-stable) | `web/src/ui/primitives/ContextDock.test.ts`, `web/src/ui/tooltip/LayerTTooltip.test.ts` |
| `PERF-CI-05` | [req-tdvf1a](../specs/ui/web/shell-continuity-and-perf.md#req-tdvf1a-idle-row-and-context-work-is-lazy-and-referentially-stable) | `web/src/desktop/tiling/DesktopCockpitShell.test.ts`, `web/src/desktop/attention/useDesktopAttentionController.test.ts` |
| `PERF-CI-06` | [req-wb8a12](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a12-large-destination-pickers-bound-mounted-rows) | `web/src/SessionDestinationTree.test.ts`, `web/src/SessionContextPicker.test.ts` |

### 2.2 Hot-path layout reads, observers & restore watchdogs (`ci-count`)

| ID | Canonical invariant | Enforcing Test |
| --- | --- | --- |
| `PERF-CI-07` | [req-wb8a06](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a06-logical-navigation-avoids-hot-path-layout-scans) | `web/src/desktop/commands/desktopCommandHelpers.test.ts` |
| `PERF-CI-08` | [req-wb8a06](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a06-logical-navigation-avoids-hot-path-layout-scans) | `web/src/desktop/commands/desktopSurfaceKeydown.test.ts` |
| `PERF-CI-09` | [req-wb8a07](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a07-layer-observation-does-not-react-to-its-own-paint) | `web/src/desktop/commands/desktopKeyOwnership.test.ts`, `web/src/desktop/desktopLayerFocusStore.test.ts` |
| `PERF-CI-10` | [req-wb8c06](../specs/ui/web/composer-transcript-and-mobile.md#req-wb8c06-restore-has-bounded-seeking-and-a-separate-watchdog) | `web/src/transcript/useTranscriptAnchorEffects.test.ts` |
| `PERF-CI-11` | [req-fmj463](../specs/ui/web/shell-continuity-and-perf.md#req-fmj463-scroll-and-streaming-avoid-speculative-work) | `web/src/transcriptScrollPerf.test.ts` |
| `PERF-CI-12` | [req-wb8c06](../specs/ui/web/composer-transcript-and-mobile.md#req-wb8c06-restore-has-bounded-seeking-and-a-separate-watchdog) | `web/src/transcript/useTranscriptAnchorEffects.test.ts` |
| `PERF-CI-13` | [req-fmj463](../specs/ui/web/shell-continuity-and-perf.md#req-fmj463-scroll-and-streaming-avoid-speculative-work) | `web/src/MermaidDiagram.test.ts`, `web/src/transcriptSessionCache.test.ts`, `web/src/replica.test.ts`, `web/src/deliveryPolicy.test.ts` |
| `PERF-CI-14` | [req-30a54c](../specs/ui/web/shell-continuity-and-perf.md#req-30a54c-telemetry-callbacks-are-explicitly-bounded) | `web/src/webkitStallProbe.test.ts` |
| `PERF-CI-15` | [req-30a54c](../specs/ui/web/shell-continuity-and-perf.md#req-30a54c-telemetry-callbacks-are-explicitly-bounded) | `web/src/uiResponseCapture.test.ts` |
| `PERF-CI-16` | [req-fmj463](../specs/ui/web/shell-continuity-and-perf.md#req-fmj463-scroll-and-streaming-avoid-speculative-work) | `web/src/sharedEditorThemes.test.ts` |
| `PERF-CI-17` | [req-fmj463](../specs/ui/web/shell-continuity-and-perf.md#req-fmj463-scroll-and-streaming-avoid-speculative-work) | `web/src/appendOnlyStyles.test.tsx`, `web/src/desktop/desktopLayerFocusStore.test.ts` |
| `PERF-CI-19` | [req-wb8a11](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a11-sidebar-selection-and-row-memoization-isolate-updates) | `web/src/sessionRowReconnect.test.ts` |
| `PERF-CI-20` | [req-7n4c2k](../specs/ui/web/shell-continuity-and-perf.md#req-7n4c2k-one-session-switch-commits-its-result-once) | `web/src/sessionSwitchCommits.test.ts` |
| `PERF-CI-21` | [req-30a54c](../specs/ui/web/shell-continuity-and-perf.md#req-30a54c-telemetry-callbacks-are-explicitly-bounded) | `web/src/uiContinuity/cost.test.ts` |
| `PERF-CI-22` | [req-30a54c](../specs/ui/web/shell-continuity-and-perf.md#req-30a54c-telemetry-callbacks-are-explicitly-bounded) | `web/src/uiContinuity/cost.test.ts` |

### 2.3 Static anti-pattern ratchet (`ci-static` — Phase 2)

| ID | Canonical rule |
| --- | --- |
| `PERF-ST-01`, `PERF-ST-02` | [req-wb8a13](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a13-static-performance-findings-require-exact-expiring-waivers) |
| `PERF-ST-03`, `PERF-ST-04` | [req-cwqqab](../specs/ui/web/performance-budgets.md#req-cwqqab-performance-policy-separates-deterministic-gates-release-evidence-and-triage) |

[Waiver records](../web/perf-waivers.json).

## 3. Lab browser budgets (`lab` — isolated unprofiled Chromium)

[req-msws1v](../specs/ui/web/performance-budgets.md#req-msws1v-quiet-unprofiled-lab-verdicts-measure-the-required-scenarios), [req-0nj8ry](../specs/ui/web/performance-budgets.md#req-0nj8ry-reference-workload-and-five-independent-acceptance-tracks).

### 3.1 Lab measurement protocol (required before asserting verdicts)

[req-msws1v](../specs/ui/web/performance-budgets.md#req-msws1v-quiet-unprofiled-lab-verdicts-measure-the-required-scenarios), [req-0nj8ry](../specs/ui/web/performance-budgets.md#req-0nj8ry-reference-workload-and-five-independent-acceptance-tracks).

### 3.2 Lab scenario matrix (10 scenarios: 6 existing + 4 Phase 2 additions)

`PERF-LAB-01`–`PERF-LAB-10`: [req-msws1v](../specs/ui/web/performance-budgets.md#req-msws1v-quiet-unprofiled-lab-verdicts-measure-the-required-scenarios).

### 3.3 Desktop WebKit interaction lab

`nix develop -c just webkit-perf-lab` drives the desktop-perf fixture (500
sessions) in the pinned Playwright WebKit with trusted clicks and keys. For
each click it reports the time from pointerup to the first commit, the last
commit before the first frame, and the first two frames, with the commit
count. A separate, untimed pass names the components that started each commit;
a second commit before the first frame is what `PERF-CI-20` guards against.

To compare a change, build both bundles and let them alternate:

```sh
node tools/idb-browser-bundle.mjs "$dir" desktop-perf   # in each checkout
just webkit-perf-lab base=/base/fixture.js new=/new/fixture.js --out receipt.json
```

The receipt records load and CPU pressure around every run. A run on a busy
host is marked invalid and the command fails; do not quote its numbers. This
is Linux WebKit without a display, so it ranks changes and does not predict
the field percentiles of section 4.

## 4. Physical device (`device`) and production (`prod`) budgets

[req-3hc0rg](../specs/ui/web/performance-budgets.md#req-3hc0rg-physical-device-track-has-its-own-criteria), [req-9f6aka](../specs/ui/web/performance-budgets.md#req-9f6aka-only-eligible-aggregate-cohorts-produce-field-verdicts).

### 4.1 Mobile & Desktop WebKit (`device` — physical hardware acceptance)

`PERF-DEV-01`–`PERF-DEV-03`: [req-3hc0rg](../specs/ui/web/performance-budgets.md#req-3hc0rg-physical-device-track-has-its-own-criteria).

### 4.2 Production SLOs (`prod` — admitted cohorts)

`PERF-PROD-01`–`PERF-PROD-06`: [req-9f6aka](../specs/ui/web/performance-budgets.md#req-9f6aka-only-eligible-aggregate-cohorts-produce-field-verdicts).

## 5. Governance, waivers, and phased rollout

[req-cwqqab](../specs/ui/web/performance-budgets.md#req-cwqqab-performance-policy-separates-deterministic-gates-release-evidence-and-triage), [req-wb8a13](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a13-static-performance-findings-require-exact-expiring-waivers).

### 5.1 Governance & machine-readable waivers

[req-cwqqab](../specs/ui/web/performance-budgets.md#req-cwqqab-performance-policy-separates-deterministic-gates-release-evidence-and-triage), [req-wb8a13](../specs/ui/web/shell-continuity-and-perf.md#req-wb8a13-static-performance-findings-require-exact-expiring-waivers).

### 5.2 Phased roadmap

Historical rollout roadmap; [req-cwqqab](../specs/ui/web/performance-budgets.md#req-cwqqab-performance-policy-separates-deterministic-gates-release-evidence-and-triage).
