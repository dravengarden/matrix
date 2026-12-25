# Side questions

A side question is a temporary conversation beside a session. It has no prompt,
turn, transcript or queue entry, and a page refresh forgets it.

## Surfaces

The phone shows a compact card sheet and the desktop a floating panel; both use
the same content. The card closes by its Close button, the scrim, a drag or
Escape, and closing keeps the conversation. Clear ends it. A question appears as
a message when it is sent, with a pending row below it. A failed question stays,
with a plain reason and a Retry button that only a person presses.

## Failures

The worker turns an ACP error into a plain reason (not available here, sign-in,
usage limit, session not running) or "The provider could not answer." Clients
and the Controller get only that reason; the wire carries nothing else.

There are two log lines, joined by the session:

- The worker logs `side question refused by the provider` with `session`,
  `acp_code`, `reason` and `detail`. `detail` is at most 200 characters of the
  provider's message: credentials are redacted, the question and earlier answers
  become `[text]`, and the whole detail is withheld when it still repeats a
  longer part of them.
- The Controller logs `side question failed` with `session`, `provider` and
  `reason`. This line also covers failures without a provider error, such as a
  timeout or a session that is not running.

A worker from an older release writes no line of its own and reports only
"Side question failed".

## What the Controller refuses

Only a person's client may ask, stop or clear a side question. An automation
credential, an agent and Matrix itself are refused.

A side question reaches a live worker without the queue or a launch, so for
Claude Code the Controller applies their checks itself: a held or blocked
account, one whose state is not known, a retired card, a sign-in that is being
renewed, and missing account records. The uninstall fence applies to every
Provider.

One question runs at a time per session and per Claude account. A person rarely
needs two, and one rules out a burst. Its turn ends with its answer, a stop or
Clear. When no ending arrives within six minutes, it counts as unclear.

The ending also says something about the account:

- **"This provider needs you to sign in again."** holds the account at once, as
  a rejected sign-in in a turn does. The worker says this for some errors that
  are ambiguous in a turn; here the safe side is taken.
- **An unclear ending** stops further side questions on that account, Retry
  included, until a person clears a side question that showed it. Unclear are
  "The provider could not answer.", a timeout, a synthetic answer (the CLI wrote
  it, also for an API error) and any sentence the Controller does not know.
- A usage limit, a session that is not running and a missing feature say
  nothing about the account.

The worker names no refusal code, so `verification_required` and
`account_on_hold` arrive as an unclear ending: they stop side questions, not
queued prompts, which find the refusal themselves. All this is kept in memory
and forgotten when the Controller restarts, except the hold.

## Execution-bound Claude Code sessions

The Claude Code adapter advertises side questions, but in an execution-bound
session the launcher (`allowedControl` in `plugins/claude-code/runtime/launch.mjs`)
answers the `side_question` control with "Execution configuration is owned by
Matrix". Every question would fail before it reaches the provider, so the
Controller does not offer the feature there (`offered` in
`src/remote_runtime/btw.rs`). Colocated and unbound sessions keep it. Remove the
exception when the launcher admits the control or withdraws the capability.

## DeepSeek releases

Matrix negotiates BTW through `agentCapabilities._meta["cowboy/sideQuestion"]`
on ACP v1. Keep the feature unavailable when the adapter omits that capability.

| Plugin | Adapter | Source builder that applies the delta |
| --- | --- | --- |
| claude-deepseek | claude-agent-acp 0.117.1 | plugins/claude-code/runtime/build.ts |
| codex-deepseek | codex-acp 2.15.0 | plugins/codex/runtime/build.ts |

Both DeepSeek plugins currently use `mode: "registry"` in the corresponding
`third_party/<adapter>/upstream.json`. Their `provider.json` dependencies bind
the unmodified npm tarballs by URL and integrity. The shared `lock.json`
selects a `node_npm` recipe for each adapter. `build.ts` installs
`packages/<adapter>/package-lock.json` and runs the package's launcher against
the registry distribution. This path never applies `cowboy-side-question`.
Changing the consumer declaration alone would leave those binaries unchanged.

For a source release, reuse the adapter preparation and build steps from the
listed builders, including `tools/third-party.ts prepare` and upstream tests.
Package the patched distribution with each variant's own launcher, CLI and
isolated home and environment. Keep the standard provider's mutable state out
of both variants. Switch the consumer mode to `source` with that build change,
bind the source series and builder to the release inputs, and issue new signed
plugin versions. Verify the packaged adapters negotiate the capability and
complete, cancel and discard a side conversation with each variant's backend.
