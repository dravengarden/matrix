---
description: Canonical atomic outbox and persistence lifetime pointers; historical release evidence.
---

# Atomic browser outbox deltas

Current contracts: [client state synchronization](../specs/domains/client-state-sync.md) and [client resource lifetimes](../specs/domains/client-resource-lifetimes.md). The published and activated release receipt remains historical evidence, not a current browser acceptance result.

[Archived original at 68fa6edae](https://github.com/dravengarden/matrix/blob/68fa6edae9e525ce66d550eb02c406847f5a7e8f/docs/atomic-idb-outboxes.md).

## The race

[req-6d3c5d](../specs/domains/client-state-sync.md#req-6d3c5d-durable-mutations-commit-before-transport), [req-6d3c5f](../specs/domains/client-state-sync.md#req-6d3c5f-the-outbox-merges-deltas-never-blind-saves), [req-2gefm1](../specs/domains/client-resource-lifetimes.md#req-2gefm1-outbox-observation-and-commit-are-one-owner-specific-delta-boundary). [IDB implementation](../components/state-sync-idb); [Historical isolated acceptance/details](https://github.com/dravengarden/matrix/blob/68fa6edae9e525ce66d550eb02c406847f5a7e8f/docs/atomic-idb-outboxes.md#the-race).

## Observation, commit and lifetime

[req-6d3c5e](../specs/domains/client-state-sync.md#req-6d3c5e-hydration-is-single-flight-and-lossless), [req-6d3c5f](../specs/domains/client-state-sync.md#req-6d3c5f-the-outbox-merges-deltas-never-blind-saves), [req-2gefm1](../specs/domains/client-resource-lifetimes.md#req-2gefm1-outbox-observation-and-commit-are-one-owner-specific-delta-boundary), [req-rp93va](../specs/domains/client-resource-lifetimes.md#req-rp93va-indexeddb-connection-lease-is-held-through-native-terminal-evidence). [IDB implementation](../components/state-sync-idb); [Historical isolated acceptance/details](https://github.com/dravengarden/matrix/blob/68fa6edae9e525ce66d550eb02c406847f5a7e8f/docs/atomic-idb-outboxes.md#observation-commit-and-lifetime).

## Compatibility and remaining P3 exits

[req-6d3c5a](../specs/domains/client-state-sync.md#req-6d3c5a-dataset-identity-binds-service-and-principal), [req-6d3c5g](../specs/domains/client-state-sync.md#req-6d3c5g-indexeddb-failures-degrade-never-destroy), [req-z9prpc](../specs/domains/client-resource-lifetimes.md#req-z9prpc-permanent-product-sign-out-seals-before-releasing-persistence). [IDB implementation](../components/state-sync-idb); [Historical isolated acceptance/details](https://github.com/dravengarden/matrix/blob/68fa6edae9e525ce66d550eb02c406847f5a7e8f/docs/atomic-idb-outboxes.md#compatibility-and-remaining-p3-exits).

## Verification

[req-2gefm1](../specs/domains/client-resource-lifetimes.md#req-2gefm1-outbox-observation-and-commit-are-one-owner-specific-delta-boundary), [req-rp93va](../specs/domains/client-resource-lifetimes.md#req-rp93va-indexeddb-connection-lease-is-held-through-native-terminal-evidence), [req-6d3c5f](../specs/domains/client-state-sync.md#req-6d3c5f-the-outbox-merges-deltas-never-blind-saves). [IDB implementation](../components/state-sync-idb); [Historical isolated acceptance/details](https://github.com/dravengarden/matrix/blob/68fa6edae9e525ce66d550eb02c406847f5a7e8f/docs/atomic-idb-outboxes.md#verification).
