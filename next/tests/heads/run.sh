# From the repository root in the pinned shell. $1 is a private file with the
# built release inputs (pkgs, previous, machine, worker, workerd, executor). The service is built
# from this checkout, `previous` is the release before it. Nothing runs on this host.
# $3 is how often Stop and End meet a cut.
set -euo pipefail
export INPUTS=$(realpath "$1") PROVIDER=${2:-codex} CUTS=${3:-3}
here=next/tests/heads
work=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
cargo build --quiet --locked -p cowboy-plugin-sdk --bin cowboy-plugin-pack
python3 "$here/content.py" "${CARGO_TARGET_DIR:-target}/debug/cowboy-plugin-pack" "$work/package" "$PROVIDER"
(
  cd next
  open=()
  if [[ $PROVIDER == claude-code ]]; then open=(--features claude-open); fi
  tools/with-llvm cargo build --quiet --locked -p service --bin service "${open[@]}"
  wasm=$(bash crates/session-core/build-wasm.sh | tail -1)
  bash packs/session/stage.sh "$wasm" "$work/session"
  target=$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
  cp "$target/debug/service" "$work/service"
)
export CONTENT=$work/package/content SESSION=$work/session SERVICE=$work/service
nix build --impure --no-link --print-out-paths -L --expr '
  let
    env = builtins.getEnv;
    inputs = import (builtins.toPath (env "INPUTS"));
    file = name: variable: builtins.path { path = builtins.toPath (env variable); inherit name; };
  in import (builtins.toPath (env "PWD" + "/next/tests/heads/guest.nix")) (inputs // {
    content = file "provider-content" "CONTENT";
    session = file "session-pack" "SESSION";
    service = file "service" "SERVICE";
    provider = env "PROVIDER";
    cuts = env "CUTS";
  })'
