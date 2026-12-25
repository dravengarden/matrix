# Matrix Actor SDK v1

Import the local barrel from TypeScript Actor Pack tests. The SDK has no runtime dependencies.

```ts
import { ActorTestHarness, transition } from "./index.ts";

type State = { count: number };
const home = new ActorTestHarness<State>({
  actorId: "counter",
  initialState: { count: 0 },
  dailyCapMinor: 100,
});
const { actorId, version, state } = home.snapshot;
const proposal = transition<State>(actorId, version, "increment-1")
  .setState({ count: state.count + 1 })
  .appendLog({ event: "increment" })
  .emitMessage({ recipient: "reporter", payload: 1 })
  .scheduleWake({ atMs: 500, payload: "check" })
  .reserveEffect({ effectId: "notify-1", class: "idempotent", payload: 1 })
  .reserveBudget({ effectId: "notify-1", reservedMinor: 10 })
  .build();

home.commit(proposal);
home.commit(proposal); // Original version, replay true, no duplicate work
const attempt = home.dispatchEffect("notify-1", 0);
home.settleEffect("notify-1", attempt, "applied", 7); // Refund 3
```

## Writing deterministic tests

- **K1** Use plain JSON state and payloads. Omit setState to preserve state. Each commit appends one log entry containing the ordered events. Use referenceObject for already published bytes. The host keeps an Object while its digest stands in the actor's state, so store the digest there and not only inside another Object. Catch ActorSdkValidationError and inspect field, constraint and value. Reuse the same opId and payload after an uncertain commit.
- **Time** The clock starts at UTC millisecond zero unless nowMs is supplied. advanceClockAndFireWakes returns due timers once. deliverPendingMessages drains the outbox. Neither method invokes a handler.
- **K2** A missing budget hold means zero cost. Unsettled holds survive midnight. Actual charges count against the reservation day. dispatchEffect combines worker start and send claim. Pass its generation to workerLost or settleEffect. After loss, supply matching Provider evidence to reconcileRetry before another dispatch. Abandoned Class 3 sends require an external evidence reference for settlement.
- **K3** Provide a bindingKey, resourceId, kind, metadata and future expiresAtMs. Call `releaseResource(resourceId, bindingKey, generation)` with the observed resource, scope and generation. Expired resources still appear in listUnreleasedResources for cleanup until released or replaced.
- **Deployment** Classify the complete heldCapabilities on the exact artifactDigest. Only a first_party actor_pack with zero or more read capabilities qualifies as normal. The activator alone establishes the rollback target and reader floor.

## What the host sends

The host posts `{now_ms, snapshot, op_id, input}` to `/transition` for each turn and reads back the proposal. `now_ms` is the host clock and not part of the operation's identity. A turn that delivers committed work has one of these inputs:

- `{type: "matrix.message", from, payload}` for a message from another actor.
- `{type: "matrix.undelivered", recipient, reason, payload}` in answer to a message whose recipient was deleted. `payload` is the original one.
- `{type: "matrix.wake", atMs, payload}` for a due wake.
- `{type: "matrix.effect", payload: {effectId, kind, outcome, result}}` for a settled effect. `outcome` is `applied`, `not_applied`, `partially_applied` or `unknown`.

A Pack sends messages to Packs only. The host refuses a proposal with a message to one of its own Rust actors (`session:`, `library`, `call:` and so on) or with an effect ID that starts like theirs (`session/`, `session-create:`, `command/`, `push/`). A Pack reaches them through its effects.

The host dispatches an effect only if its payload has a `kind` that the host registered for the Pack's component. An effect that can prompt an agent must be `unverifiable`, or the host answers `not_applied`. Delivery is at least once with a stable `op_id`. Entries can arrive out of order after a failure.

The harness simulates commits, replay, wakes, effect retries and settlement, and resource binding and release for one actor and Home epoch. The Rust `actor_ledger` handles `cancel_never_sent` and resource `renew` outside the harness. It compares sorted JSON requests locally. Rust owns authentication, canonical digests, CAS publication and pinning, shared budget enforcement, durable transactions and approval checks. Classification alone grants no authority.

Run `nix develop -c bun test contracts/actor-sdk-v1/` from the repository root.
