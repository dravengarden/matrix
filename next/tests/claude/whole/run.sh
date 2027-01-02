# From the repository root in the pinned shell. $1 is whole, cuts, crash, empty, shared, chain or chain-control, $2 an
# opened installation, $3 a private file with the other built release inputs
# (pkgs, previous, machine, worker, executor). Nothing runs on this host.
set -euo pipefail
export SCENARIO=$1 INSTALLATION=$2 INPUTS=$(realpath "$3")
here=next/tests/claude/whole
work=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
cargo build --quiet --locked -p cowboy-plugin-sdk --bin cowboy-plugin-pack
(cd next/tools/cutover && ../with-llvm cargo build --quiet --locked)
kind=strict
[ "$SCENARIO" = shared ] && kind=shared
python3 "$here/content.py" "${CARGO_TARGET_DIR:-target}/debug/cowboy-plugin-pack" "$work/package" "$kind"
export CONTENT=$work/package/content
python3 "$here/content.py" "${CARGO_TARGET_DIR:-target}/debug/cowboy-plugin-pack" "$work/earlier" earlier
export EARLIER=$work/earlier/content
CUTOVER=$(cd next/tools/cutover && cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/cutover
export CUTOVER
if [[ "$SCENARIO" = chain* ]]; then
  # The sender of the page. CELLS picks some of the table, for example accepted/service.
  bun build next/gui/fixture/claudeChain.ts --target=bun --outfile "$work/chain.js" > /dev/null
  export CHAIN=$work/chain.js
fi
[ "$SCENARIO" != chain-control ] || CELLS="handed over/nothing"
export CELLS=${CELLS-}
code=0
nix build --impure --no-link --print-out-paths -L --expr '
  let
    env = builtins.getEnv;
    inputs = import (builtins.toPath (env "INPUTS"));
    file = name: variable: builtins.path { path = builtins.toPath (env variable); inherit name; };
  in import (builtins.toPath (env "PWD" + "/next/tests/claude/whole/guest.nix")) (inputs // {
    installation = builtins.storePath (env "INSTALLATION");
    content = file "claude-content" "CONTENT";
    earlier = file "claude-earlier" "EARLIER";
    cutover = file "cutover" "CUTOVER";
    scenario = env "SCENARIO";
    chain = if env "CHAIN" != "" then file "chain.js" "CHAIN" else null;
    cells = env "CELLS";
  })' 2>&1 | tee "$work/log" || code=$?
if [ "$SCENARIO" = chain-control ]; then
  # The broken page must be noticed as a second hand-over of the same press.
  [ "$code" != 0 ] && grep -q "AssertionError: ('handed over', 'nothing', 'duplicate hand-over', 2, 2)$" "$work/log"
elif [ "$SCENARIO" = shared ]; then
  # The control must fail, and only for the repeated request.
  [ "$code" != 0 ] && grep -q "AssertionError: duplicate request$" "$work/log"
else
  exit "$code"
fi
