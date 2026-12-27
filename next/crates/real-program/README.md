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

Every cut uses a fresh Machine state directory. The supervisor sends SIGKILL
before and after each link history or queue file replacement, reopens the
same files in a new endpoint, inspects the committed prefix and repeats
the recorded IDs without a second write. A start remains unknown even with
a snapshot. Only a matching turn start proves prompt delivery.

This tests the link with a process-crash fixture. It does not test power
loss, reconnection after a cut, verification of a real identity, signed
provider installation, worker spawning, or the separate joined service's
HTTP, Pack and SQLite commit path.
