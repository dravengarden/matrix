---
description: Retired executable-widget design route; current JSON widget and compatibility pointers.
---

# Widget apps, phase B: full-DOM apps in an opaque sandbox

**Retired design.** Executable widget apps are no longer a product capability. Use [JSON-only widget rendering](widgets.md#json-only-widget-rendering) and the [widget rendering Living Spec](../specs/ui/web/widget-rendering.md) for current behavior. Former frame, signed-view and receipt sections below are compatibility and history pointers only, not an admission or rollout matrix.

## 1. Goal, invariants and what a browser frame cannot give

Current compatibility/defensive boundary: [req-4083bv](../specs/ui/web/widget-rendering.md#req-4083bv-widget-documents-are-typed-json-never-executable-apps), [req-934h0v](../specs/ui/web/widget-rendering.md#req-934h0v-retained-frame-defenses-are-not-retired-app-admission).

## 2. Why phase A cannot simply grow

Historical section, not current product policy.

## 3. Network-free boot

Current compatibility/defensive boundary: [req-934h0v](../specs/ui/web/widget-rendering.md#req-934h0v-retained-frame-defenses-are-not-retired-app-admission), [req-a8k3sm](../specs/domains/accounts/product-auth-and-security.md#req-a8k3sm-document-isolation-headers).

## 4. Frame, handshake and generations

Current compatibility/defensive boundary: [req-934h0v](../specs/ui/web/widget-rendering.md#req-934h0v-retained-frame-defenses-are-not-retired-app-admission), [req-n9s002](../specs/domains/native-client.md#req-n9s002-scoped-native-ipc-and-desktop-links).

## 5. Messages, floods and lifetime

Current compatibility/defensive boundary: [req-4083bv](../specs/ui/web/widget-rendering.md#req-4083bv-widget-documents-are-typed-json-never-executable-apps), [req-934h0v](../specs/ui/web/widget-rendering.md#req-934h0v-retained-frame-defenses-are-not-retired-app-admission).

## 6. Contract

Current compatibility/defensive boundary: [req-4083bv](../specs/ui/web/widget-rendering.md#req-4083bv-widget-documents-are-typed-json-never-executable-apps).

## 7. Admission and acceptance

Current compatibility/defensive boundary: [req-4083bv](../specs/ui/web/widget-rendering.md#req-4083bv-widget-documents-are-typed-json-never-executable-apps), [req-934h0v](../specs/ui/web/widget-rendering.md#req-934h0v-retained-frame-defenses-are-not-retired-app-admission), [req-n9s003](../specs/domains/native-client.md#req-n9s003-native-bridge-acceptance-boundary).

### 7.1 Prototype evidence (2026-11-09)

Historical section, not current product policy.

### 7.2 Steps 1a and 1b (2026-11-09)

Historical section, not current product policy.

### 7.3 Same-origin shell (2026-11-11)

Historical section, not current product policy.

### 7.4 First admission (2026-11-11)

Historical section, not current product policy.

### 7.5 Product row (2026-11-11)

Historical section, not current product policy.

## 8. Infrastructure

Current compatibility/defensive boundary: [req-934h0v](../specs/ui/web/widget-rendering.md#req-934h0v-retained-frame-defenses-are-not-retired-app-admission).

## 9. Order of work

Historical section, not current product policy.

## 10. Phase C trust tiers (owner direction, 2026-11-11; not yet approved)

Current compatibility/defensive boundary: [req-kmv9f2](../specs/ui/web/widget-rendering.md#req-kmv9f2-retained-signed-mcp-view-contracts-do-not-confer-executable-authority).

## 11. Review record

Historical section, not current product policy.
