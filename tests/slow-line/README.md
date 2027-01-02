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

`again` restarts the service under the open page and counts from the first
request the new service can answer up to the live line. `phone` and `mac` are
the two real lines of the owner.

For the delivered-history regression run
`SLOW_CONFIG='{"transcript_follow":true}' bash tests/slow-line/stand.sh /fresh/five /page /results queueRows`
with the same tools as above. This standalone Chromium check exits nonzero on failure.
It checks the page's actual queue-only history and the visible queue count on
first open, reload and after sending one more prompt to the scripted Machine.
With follow enabled it also requires the new prompt's operation ID in a
delivered record on the page's own follow stream. A history reread cannot
satisfy that assertion.

`PLACE=$PWD/next/place/slow-line.mts` puts the gateway of `next/place` between the browser and the edge, in
a network namespace from which nothing but the service's SSH port can be
reached. The browser finds the service's own name there, as a phone does by its
Stormbird rule; the service's own address comes second. That program runs the
real line program, edge, samplers and timings collector over four SSH lines:
two direct ones and two through made-up proxies. `issuer.mts` is a made-up
Cardea, so that the case `signin` goes through the real sign-in of the service.
Name `SSH`, `SSHD`, `SSH_KEYGEN`, `NC` and `PYTHON` with it, and `NEXT_PAGE`,
the next release of the page, for the case `update`. The case `lost` takes the
first way while a message leaves and checks that the Machine got it once,
`blind` takes the collector away. `away` takes both ways and opens the service's own
address, which is blocked until then. Measure every line and screen in a stand
of its own there: work moves conversations in the phone's list, and a case that
failed halfway leaves the ways as they were. The lines `quiet` and `busy` are the two
evenings as measured. `PLACE_CC=bbr` sets how the gateway sends.

`NODE=1` with it starts the service a second time beside the gateway, in the
role of a node with a copy of its own. The case `apart` takes every way to the
service away, opens the app and a conversation that this browser never had, and
waits until the page says that its state is old. `worst` is a line with 18 %
loss and 40 KB/s, for the phone without a gateway and for the gateway alike.

Every browser needs about 1 GB. Without that room it is killed, and a case then
fails with "Target crashed".

A conversation whose prompt cache expired goes on in a fresh one. This check
sends one prompt to such a conversation on each screen of both engines, looks
for the line that says so, and counts the prompts at the scripted Machine:

```bash
SLOW_PROVIDER=antigravity SLOW_USED=90000 SLOW_PROMPTS=2 ... websocket::slow_guest::seed   # as above, into /fresh/rested
python3 tests/slow-line/rest.py /fresh/rested 5
SLOW_USED=90000 SLOW_CONFIG='{"cache_renewal":true}' bash tests/slow-line/stand.sh /fresh/rested /page /results renewal
```

`SLOW_PROVIDER` is `codex` without a choice. With `antigravity` name it for
`stand.sh` too, with `SOCAT`, and take `session_options` and `access_modes` out
of the offers: the scripted worker does not confirm a model.
