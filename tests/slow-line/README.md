# Slow line stand

Measures what a person waits for when the line to the service is bad. It runs
the real service, the edge with the settings of the installed one and the built
page. A scripted Machine answers. Chromium and WebKit reach them through a
network of their own whose delay, jitter, loss and speed are set with `netem`.
The static page files come from a second host on a line that stays good.
No root, no account, nothing outside the machine.

From the repository root, in the pinned shell:

```bash
cd next && cargo build --release -p service --bin service
cargo test --release -p service --all-features --test host --no-run   # prints the path of HOST_TEST
bash packs/session/stage.sh "$(bash crates/session-core/build-wasm.sh | tail -1)" /fresh/session
cd ..
# Five real conversations, then 500 of them.
SESSION_FIXTURE=/fresh/session SLOW_OFFERS=$PWD/tests/slow-line/offers.json SLOW_ROOT=/fresh/five \
  "$HOST_TEST" --ignored --exact websocket::slow_guest::seed --nocapture
python3 tests/slow-line/scale.py /fresh/five /fresh/ledger 500
# The page has to name https://files.slow.test as its bundle host (next/install/assemble.py --bundle).
HOST_TEST=... SERVICE=... CADDY=... bash tests/slow-line/stand.sh /fresh/ledger /page /results 200 evening
```

Lines and cases are listed at the top of `measure.mts`. Each case prints one
JSON row: milliseconds as a person sees them, the longest chain of requests one
after the other, all requests, and the bytes on the line in both directions with
their headers. `report.py` makes a table of two result files.

The service syncs while an answer grows, so put `TMPDIR` on a disk with fast
syncs or in memory. At 7 ms and more for a sync an answer lags for seconds.

The numbers depend on the load of the machine. Compare two builds in one run,
one after the other, and look at the round trips first: they do not depend on it.

`read` and `send` have to be among the cases before `stream`, `stop` and
`approve`: they open and wake the session that the later cases use.
`SLOW_CONFIG='{"transcript_follow":true}'` adds settings to the service, and
`EDGE_RTO_MAX_MS` limits how long the edge waits before it repeats a lost
segment (Linux 6.15 or later).

For the delivered-history regression run
`SLOW_CONFIG='{"transcript_follow":true}' bash tests/slow-line/stand.sh /fresh/five /page /results queueRows`
with the same tools as above. This standalone Chromium check exits nonzero on failure.
It checks the page's actual queue-only history and the visible queue count on
first open, reload and after sending one more prompt to the scripted Machine.
With follow enabled it also requires the new prompt's operation ID in a
delivered record on the page's own follow stream. A history reread cannot
satisfy that assertion.

## Focused delivery checks

Run the same isolated stand with `mixedHistory` or `lostAnswer` in place of the line
names. Use the standard seed (at least two sessions and three prompts per
session). The first action changes only the stopped private copy of session 1.
It seeds a taken steer, uncertain outcome, queued and withdrawn entries and
one unreadable prompt that must remain held. Chromium desktop and WebKit phone
check the outgoing bubble, warning, queue badge, rows and actions before and
after reload. The second action drops the acknowledgement after real acceptance,
reloads, checks the matching lookup and visible answer, and requires exactly
one prompt at the scripted Machine. HTTP retries on the original number are allowed.
