# Real Machine guest test

Use the same separately packaged, browser-free Machine store output as the
coexistence VM. The guest starts that program on loopback. No resident,
provider, account or service runs on the build host. The endpoint is a Cargo
example so the workspace build does not install it.

In the repository development shell, after integrating the workspace lockfile,
set `CANDIDATE` to the immutable output directory containing
`bin/next-machine-copy`. Run from the repository root through the build queue.

```sh
(cd next && cargo build --locked -p real-program --example endpoint)
export DRIVER="$(realpath next/target/debug/examples/endpoint)"
export CANDIDATE
nix build -L --no-link --impure --expr '
  let project = builtins.getFlake (builtins.getEnv "PWD");
  in import ./next/crates/real-program/vm.nix {
    pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
    candidate = builtins.storePath (builtins.getEnv "CANDIDATE");
    driver = builtins.path { path = builtins.getEnv "DRIVER"; name = "guest-link"; };
  }'
```

The Rust endpoint uses `machine-link`, the account authority with test state,
and native `session-core` queue decisions. The guest transports the endpoint's
JSON over the Machine WebSocket. On the first Ensure the harness registers
the made-up provider as a user unit for the broker to adopt. The worker
reports the exact launch and communicates only over the broker socket.
The resident's fallback worker command is `false`.

Both cases submit a second text while the first turn is active, then approve
the first turn's question. One stops the first turn and keeps the second text
queued. The other lets the first finish, delivers the second and stops it.
The worker checks IDs, texts, option and stop target. The driver checks the
order and number of writes and the exact visible history after each cut.

## Restart checks

Every cut uses a fresh Machine state directory. The supervisor sends SIGKILL
before and after each binding, claim, event or queue commit and immediately
after a worker command goes on the socket. It closes the old connection,
checks the reopened files against the expected prefix, and accepts a new
connection from the same Machine. The worker stays up. The fixture saves
the fake account separately so reopening does not invent a new worker.

The endpoint uses the link from f5ea5aa255 with the in-memory owners from
`machine-fake`. A test adapter saves each committed operation in its own
file. A restart rebuilds the fake directly, without sending frames or
replaying effects. The link receives pending account reports from that
fake. A ready event proves the start, a matching turn start proves a
prompt and an accepted command acknowledgement proves a control. Control
settlement and report removal are saved but have no separate kill points.

The new endpoint repeats committed IDs online. Missing worker events must
arrive by replay, including the last event if its acknowledgement was lost.
The test continues from the saved position and checks the whole history,
queue and exact command order. The worker logs each command before applying
it. The negative control sends the same approval twice after reconnect and
must fail specifically on the extra entry in that log.

The expected ending depends on the cut:

- After the attempt is saved but before it leaves, the safe ending is
  unknown. Only the earlier calls may appear. Even a worker snapshot does
  not prove which start ran. A cut before creation has no worker to query.
- Otherwise the driver completes the stop or second-turn story. For a cut
  before an input was saved, the test client supplies that input again.
  This does not prove visibility of an input before its first attempt.

## Joined service boundary

Replace the executable passed as `driver` to `vm.nix` at `Trial.start`.
The guest gives it a per-trial working directory that survives the kill.
The executable reads one client action or inbound frame per line and emits
`send` with an outbound frame, `before` or `after` with a checkpoint number
(waiting for `continue`), then `state` with the visible result.
Dropping the channel emits `closed socket` even while input is idle.
The supervisor owns the socket, cut and independent worker checks. The current checkpoint
numbers describe only the example's files. Map these to actual transactions
when replacing the example and derive visible state from the joined service.

This is process-crash evidence for the link fixture. It does not exercise
SQLite commits, the HTTP or Pack path, independent input retention, worker
launch/refusal/death, real identity verification, provider installation,
account limits across restart or power loss.

## Two guests and a five-minute line outage

Add `wide = true;` beside `driver` in the expression above to run the
network story. The two guests have separate state directories and clocks.
The service guest owns the endpoint and WebSocket server. The other guest
runs the Machine copy, its broker and an adopted fake worker. A local TCP
relay there lets the unmodified Machine use its plaintext test mode. Only
the private VM network connects the two guests. This does not test TLS.

Each guest delays outgoing packets by 100 ms. The endpoint measures a
series of three WebSocket round trips before and after the outage. The
relay uses `TCP_NODELAY` towards the service. In a short comparison, the
default relay produced 201–444 ms samples, with a 442 ms sample before reconnect.
Disabling Nagle on that socket gave 201–202 ms across all six samples.

With the first turn running and the second text waiting, the supervisor
stops the relay for five real minutes. During the outage the worker
produces the first answer and question and keeps sending heartbeats to
its local broker. The supervisor coordinates the fake over the guest consoles,
including copying its synthetic launch description. It never copies the
worker's events to the endpoint.

The same endpoint reconnects, repeats the committed IDs and consumes
replay. The story checks both answers, the question and its resolution,
the queue and the targeted stop. The supervisor compares the worker's
own log against the exact call sequence and waits for the last event's
acknowledgement. This covers a broken connection with failed redials.

## Silent connection

Use `silent = true;` to run the same story with both directions dropping
all packets for 36 seconds. The relay stays up. A ping must go unanswered
while the local WebSocket remains open. The Rust link must retire its
channel at the 30-second idle deadline without any further input. Only
then does the transport close the socket. The supervisor checks that the
channel expired before it restores traffic and checks replay and worker
calls as above. All elapsed times use local monotonic clocks.
