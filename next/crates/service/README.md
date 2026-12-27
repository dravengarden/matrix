# Session HTTP fixture

Run these commands from the isolated workspace. The first prints a loopback
address with an ephemeral port. Use that address as `$endpoint` in another
terminal. All identifiers and choices in this example are fixture data.

```sh
cargo run -p service -- --fake fixture
```

```sh
cargo run -p cli -- --endpoint "$endpoint" create c s fixture
cargo run -p cli -- --endpoint "$endpoint" lookup s c
cargo run -p cli -- --endpoint "$endpoint" prompt p s 'First question'
cargo run -p cli -- --endpoint "$endpoint" prompt q s 'Second question'
cargo run -p cli -- --endpoint "$endpoint" list
cargo run -p cli -- --endpoint "$endpoint" history s
cargo run -p cli -- --endpoint "$endpoint" approve a s p allow 1 1
cargo run -p cli -- --endpoint "$endpoint" lookup s a
cargo run -p cli -- --endpoint "$endpoint" stop b s q
cargo run -p cli -- --endpoint "$endpoint" reasons s
```

Every command uses `POST /v1/commands` with a JSON body. See
[contract.tsp](contract.tsp) for the tagged requests and replies. Regenerate
both languages with `bun contract/build.ts crates/service` and verify with
`bun contract/build.ts crates/service --check`. The CLI prints one JSON reply
and exits unsuccessfully on refusal. A transport failure during a change
leaves its outcome unknown. Inspect the session before acting. The CLI never
retries a change or follows a redirect.

Choose a fresh operation ID for each change. Exact repeats reuse the original
operation. A repeated create reports the current start state. Reusing an accepted ID with different input fails. Create can take
an optional first text. Its operation ID then identifies that prompt too.
An accepted receipt acknowledges intake only.

History contains one entry per accepted prompt with its full text. The
fixture asks one question at a time. Read the request ID, options, epoch and
sequence from the waiting entry. Approve takes those values in that order,
with one selected option. Stop names a prompt. A stopped or denied item stays
in history with its reason. Reasons omits delivered items. When an outcome
is unknown the entry stays waiting with a reference to the previous session.
That reference is synthetic. If the previous service may hold a draft,
the fixture rejects the same text under a new ID in this session. It offers
no local draft or resend.

For an unknown start, use `lookup SESSION CREATE_OPERATION`. For an unknown
write, use `lookup SESSION APPROVAL_OPERATION`. The waiting reason gives the
attempt ID. Lookup checks that it belongs to that session and reports the
current history without creating or sending anything. Only configured test
fixtures simulate finding confirmation.

Rust keeps accepted text and reads start and write outcomes from its own
attempt records. Tests can simulate a failed, timed out, limited or unreadable
Pack. History remains available, and pending work without a known start
outcome stays unknown. Other pending work shows the availability reason.

The fixture stores at most 64 sessions and 32 prompts per session. It refuses
new work at capacity and keeps existing records available. It forgets all
data on exit. Use synthetic data only. The fixture simulates sign-in and performs no real execution. Integration replaces `fake::Fake` behind `http::Backend`. The
service must then verify sign-in and rights, resolve provider configuration,
and project committed attempts independently of plugin availability.

## Caller identity

Trusted sign-in middleware must install a request-local `http::Caller` after
verifying the signed-in person or the exact calling agent session. Without
a valid identity the router returns HTTP 401. The backend receives that
identity separately from the command. The target session, prompt text and
caller headers cannot supply it. The CLI has no identity switch.

The fixture binary assigns one synthetic agent identity to its loopback
listener. Anyone reaching that listener shares it. Only use synthetic data.
Tests simulate distinct verified callers. The fake has no sharing grants,
so only the creator can see or change a session. Receipts also bind the
caller to the exact operation and request.

At integration, map a verified person acting directly to `By::Person` and
an agent to `By::Program`. Keep the agent session with the accepted operation
for authorization and attribution. A replay must never acquire a different
caller's authority. Real sign-in and account checks remain outside the fake.

## Plugin boundary

Create names a provider. Only the host chooses a version. The CLI and HTTP
API accept no plugin path, version or rights. The initial fixture and
replacements use the same registry. Tests use immutable `Fixture` values
in place of handles to admitted, digest-named directories. Loading, contract
checks and rights grants belong to the Pack host.

A turn starts when its prompt becomes first in line. It keeps that version
through approval and uncertain write lookup. Queued text takes the current
version when its turn begins. A lost start also keeps its original version.
Removing a plugin leaves history readable and blocks its pending actions.
A different version cannot resume the pinned turn. Restoring the original
version allows the person to continue. Other providers remain available.
