# Session HTTP fixture

Run these commands from the isolated workspace. The first prints a loopback
address with an ephemeral port. Use that address as `$endpoint` in another
terminal. All identifiers and choices in this example are fixture data.

```sh
cargo run -p service -- --fake fixture
```

```sh
cargo run -p cli -- --endpoint "$endpoint" create c s fixture
cargo run -p cli -- --endpoint "$endpoint" prompt p s 'First question'
cargo run -p cli -- --endpoint "$endpoint" prompt q s 'Second question'
cargo run -p cli -- --endpoint "$endpoint" list
cargo run -p cli -- --endpoint "$endpoint" history s
cargo run -p cli -- --endpoint "$endpoint" approve a s p allow 1 1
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

Choose a fresh operation ID for each change. Exact repeats return the same
receipt. Reusing an accepted ID with different input fails. Create can take
an optional first text. Its operation ID then identifies that prompt too.
An accepted receipt acknowledges intake only.

History contains one entry per accepted prompt with its full text. The
fixture asks one question at a time. Read the request ID, options, epoch and
sequence from the waiting entry. Approve takes those values in that order,
with one selected option. Stop names a prompt. A stopped or denied item stays
in history with its reason. Reasons omits delivered items. When an outcome
is unknown the entry stays waiting with a reference to the previous session.
That reference is synthetic. No second draft or automatic resend is offered.

The fixture stores at most 64 sessions and 32 prompts per session. It refuses
new work at capacity and keeps existing records available. It forgets all
data on exit. Use synthetic data only. There is no authentication or real
execution. Integration replaces `fake::Fake` behind `http::Backend`. The
service must then bind callers and rights, resolve provider configuration,
and project committed attempts independently of plugin availability.
