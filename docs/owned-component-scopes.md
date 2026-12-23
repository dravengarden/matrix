---
description: Canonical process-local resource ownership and state-sync consumer pointers.
---

# Owned component lifetimes

Current contracts: [client resource lifetimes](../specs/domains/client-resource-lifetimes.md) and [client state synchronization](../specs/domains/client-state-sync.md). Previous component release details and acceptance evidence remain tied to the archived revision.

## Core component, not an installable Plugin

[req-6d3c5h](../specs/domains/client-state-sync.md#req-6d3c5h-local-stores-and-owned-scopes), [req-4hwrbe](../specs/domains/client-resource-lifetimes.md#req-4hwrbe-replicated-and-mirrored-owners-drain-not-compensate). [state store](../components/state-store); [state sync](../components/state-sync); Historical implementation and release evidence.

## State-sync owner boundaries

[req-6d3c5h](../specs/domains/client-state-sync.md#req-6d3c5h-local-stores-and-owned-scopes), [req-4hwrbe](../specs/domains/client-resource-lifetimes.md#req-4hwrbe-replicated-and-mirrored-owners-drain-not-compensate), [req-2gefm1](../specs/domains/client-resource-lifetimes.md#req-2gefm1-outbox-observation-and-commit-are-one-owner-specific-delta-boundary). [state store](../components/state-store); [state sync](../components/state-sync); Historical implementation and release evidence.

## Product integration and release

[req-z9prpc](../specs/domains/client-resource-lifetimes.md#req-z9prpc-permanent-product-sign-out-seals-before-releasing-persistence), [req-6d3c5a](../specs/domains/client-state-sync.md#req-6d3c5a-dataset-identity-binds-service-and-principal), [req-6d3c5h](../specs/domains/client-state-sync.md#req-6d3c5h-local-stores-and-owned-scopes). [state store](../components/state-store); [state sync](../components/state-sync); Historical implementation and release evidence.
