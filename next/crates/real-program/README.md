# Joined service and Machine guest tests

These NixOS tests run only in disposable guests. Supply the existing
browser-free Machine copy as CANDIDATE and the staged session Pack directory
(including session-core Wasm) as PACK. The endpoint uses the service HTTP
router in process, a real Journal with its own witness, the native transcript,
account authority, Pack host, and one continuous dispatcher for the account.
The example is never installed. It uses the join at
175a2e1ff7336b92e84fe4289fb96dc43742df8c.

Run from the repository root in the queued development shell. Build on a
disposable copy so the after-commit pause never enters the workspace ledger.
Keep the build directory until the last Nix test finishes.

```sh
set -eu
export CANDIDATE PACK
scratch=$(bash tools/gate-tmpdir.sh)
work=$(mktemp -d -p "$scratch")
trap 'rm -rf "$work"' EXIT
mkdir "$work/next"
cp -r next/{Cargo.toml,Cargo.lock,crates,contract,fixtures,packs} "$work/next/"
touch "$work/next/.guest-copy"
python3 next/crates/real-program/instrument.py "$work/next"
(cd "$work/next" && cargo build -p real-program --example endpoint)
export DRIVER="$work/next/target/debug/examples/endpoint"
export RUNTIME="$(dirname "$(dirname "$(realpath "$(command -v workerd)")")")"
nix build -L --no-link --impure --expr '
  let project = builtins.getFlake (builtins.getEnv "PWD");
  in import ./next/crates/real-program/vm.nix {
    pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
    candidate = builtins.storePath (builtins.getEnv "CANDIDATE");
    driver = builtins.path { path = builtins.getEnv "DRIVER"; name = "guest-link"; };
    workerd = builtins.storePath (builtins.getEnv "RUNTIME");
    pack = builtins.path { path = builtins.getEnv "PACK"; name = "session-pack"; };
  }'
```

The Machine launches the fake worker through its own user unit. The test
transport maps the made-up provider digest to the Machine's empty built-in
command selector and back on inventory. The refusal test passes the absent
digest unchanged. It expects a negative acknowledgement and no worker.
The Machine's reason lacks unhanded proof, so the service conservatively
keeps the start unknown. A separate worker kills itself after logging its
first prompt, before acknowledgement. Both tests restart the endpoint and
check the full prompt and absence of automatic retries.

## Restart checks

Each trial uses fresh directories. The guest supervisor kills the endpoint
process group after a numbered SQLite commit or immediately after a command
write. It reads the stopped Journal read-only for the committed operations,
reopens the service and checks prompt text before repeating any request.
The new endpoint reconnects to the same Machine and repeats the original
operation IDs. A claim committed before handoff must stay unknown. Otherwise
the run must finish with exactly the expected answers and stop target.
One story stops the first turn with the second prompt waiting. The other
lets the second run and stops it. The worker independently logs each start
and command before applying it. A negative control doubles the approval
after reconnect and requires the extra call to be detected.

This tests process loss after commits. It does not simulate power loss,
provider installation, production authentication, multiple accounts,
or the production host. The fixture supplies admission, time and a local
WebSocket challenge check. No provider account is used.

## Two guests and a five-minute line outage

Add `wide = true;` beside `driver` in the expression above to run the
network story. The two guests have separate state directories and clocks.
The service guest owns the endpoint and WebSocket server. The other guest
runs the Machine copy, its broker and a Machine-started fake worker. A local TCP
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
its local broker. The supervisor coordinates the fake over the guest consoles.
It never copies the worker's events to the endpoint.

The same endpoint reconnects and consumes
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

## Worker end is a separate case

The stop in each story cancels a turn. These results do not establish that
a person can end a worker and resume on a fresh worker. In a separate guest
probe on this join, the Machine acknowledged `stop_session` and logged the
process exit. The service did not receive the exit event. After reconnect,
Resume was refused with “not accepted: worker not resolved”. The Machine
routes this command through session deletion. Neither an acknowledgement
nor an empty inventory proves exit to the service.
