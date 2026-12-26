---
description: Read before adding a Rust crate, choosing Rust or TypeScript for new code, laying out an actor, or changing which checks a change must pass.
---

# Core principles: small stable Rust core, strict TypeScript, quality with speed

Matrix runs on actors. A small core changes rarely and carries what must never go wrong.
Everything else must be quick to change, without a Rust build or a restart. These
principles are decisions of the owner; only the owner changes or relaxes them.

They hold for all new code and for every part that is moved. Older code that does not
meet them yet is not an example to follow. It is brought in line in small steps, each of
which can be released alone.

### req-cp1a01: Rust holds the core and the infrastructure

Rust is the right choice for the core and for infrastructure, such as the ledger, the actor
host, storage, transport and process control. New code belongs there if at least one answer
is yes:

1. Can a wrong answer alone, with no later check in Rust, send a prompt, start a worker,
   change an account, credential or permission, lose durable data, or break a rule that
   protects a Provider account?
2. Is it on the path of every event or every prompt, or must it work while no
   TypeScript component runs?
3. Does it hold secrets, sockets, files or processes?

Everything else is business logic and belongs in TypeScript, which proposes; Rust checks
the proposal before it is stored or acted on. That the code is Rust today is no reason to
write more of it there. A migration moves existing business logic as it is and adds none
to Rust. With all TypeScript components stopped, sessions, sending, stopping and sign-in
still work.

- Verified-by: manual:In the review of a change that adds Rust code, name the question above that is answered with yes. Without one, the code goes to TypeScript or waits.

### req-cp1a02: Core and infrastructure in Rust are general, with a stable API

This holds for every core or infrastructure part in Rust, whether it is a crate or a
directory:

- **General.** Its names and types carry no business word, no Provider and no vendor. What
  differs between users of it comes in as a value or behind an interface. It solves the
  general case that is needed now, and no imagined one.
- **Stable.** Its public API is small and is the only way in. Callers do not reach into its
  storage or its private types. Changes are additions where possible; a break is a decision
  of its own, with all callers changed in the same step.

A part becomes a crate of its own only if it also depends on no other crate of Matrix, its
API has proved stable behind a facade and is recorded and checked, and its gain is
measured. Crates are split off one at a time. The actor ledger is the first and so far the
only approved one. Business code never becomes a crate to make builds faster; it moves to
TypeScript instead.

- Verified-by: manual:In the review of a core or infrastructure change, check its public API for business and Provider names, for private types that leak out and for breaks. For a new entry in the workspace members, also check the crate's points and the owner's approval.

### req-cp1a03: TypeScript for business logic is strict and generated at its borders

The newest stable compiler runs with all strict settings. `any`, unchecked casts and
non-null assertions are refused, every `switch` is complete, and no promise is left
unhandled. Rules are pure: time, randomness and effects come in or go out as data. Types
and decoders at the border to Rust are generated from one contract, never written by hand
on both sides. A changed rule with an unchanged contract goes live without a Rust build
and without a restart.

- Verified-by: manual:For new business code, check that the strict settings apply to its directory, that it has no exception without an owner and an end date, and that its border types are generated.

### req-cp1a04: One actor is one directory, and its risk follows from its rights

Code, contract, state, effects and tests of an actor are in one directory. Others use only
its contract. Its risk level follows from what it may do. An author can raise the level;
only the owner lowers it. A change of high risk gets a review by a model of another family
before it is used.

- Verified-by: manual:In the review of a new or moved actor, check that nothing outside its directory uses its private files, and that its level matches its effects.

### req-cp1a05: Speed never costs quality

Work is made faster by doing less that is useless, not by checking less that matters. A
check runs once, at the place where it finds the most: a branch runs what its change
touches, and the gate of a release runs everything.

These always hold:

- A fix has a test that failed before it. An unreliable test is a bug whose cause is
  fixed; it is never repeated until it passes.
- A move of data is tested forward, back, with a crash at each step and with an older copy.
- Code that nothing uses yet needs no review of its own. Before it is switched on, a model
  of another family reviews it, if its risk is high or it moves durable data.
- Every Controller and Machine release passes the full gate. A Web release may leave out
  the Rust tests only if nothing but Web paths changed since the last commit that passed it.
- What was not tested is said.
- Rules that protect Provider accounts are never relaxed for speed.
- The simplest code that does the work wins: no second way to do the same thing.

- Verified-by: manual:Before a release, read the gate's receipt for the exact commit, and for each part that is switched on the review of it and the list of what was not tested.

### req-cp1a06: A check says what it needs, what it makes and what it proves

Approved on 26 December 2026, for Matrix only for now. Every check declares its inputs,
its outputs and what it proves. Fleet decides on which machine it runs. An agent may
improve the scheduling, but may never reduce the required checks.

- Verified-by: manual:In the review of a new or changed check, look for its inputs, its outputs and what it proves. In the review of a scheduling change, compare the list of required checks before and after.

### req-cp1a07: No information may be lost

Every prompt, notice, result or queued item Matrix accepts ends in exactly one
visible state: delivered, waiting, or kept with its full text for a person.
Nothing silently disappears after a crash, restart, reconnect, restore, account
refusal or move to another Home.

[Only a person may resend an item whose delivery is uncertain](../domains/execution/turns-steering-and-recovery.md#req-hd4k8w-an-accepted-prompt-survives-a-controller-crash).

Only a person may end an accepted item without keeping its text by explicitly
removing it, using Clear or purging the session. Matrix never does so on its own.
Clear keeps notices that nobody has seen yet.
Every other change that ends an item names where its text stays and tests that
it can be read there in full.

- Verified-by: manual:Accept an item of each kind and exercise each case above. Check for exactly one visible state and compare the retained text with the original. Lose the acknowledgement and verify that no second send occurs without a person choosing to send again.
- Verified-by: manual:Pause the queue, add two prompts and remove one. Restart Matrix and check that the removed prompt stays gone and the other still waits with its full text.
