# Supply immutable release outputs only. The guest has no external network.
set -euo pipefail
export STAGE=$(realpath "$1") CASE=$2
: "${MACHINE:?}" "${WORKER:?}" "${CODEX:?}" "${ANTIGRAVITY:?}"
export RUNTIME=$(dirname "$(dirname "$(realpath "$(command -v workerd)")")")
scratch=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf "$scratch"' EXIT
export HARNESS="$scratch/real-program"
cp -r "$STAGE/real-program" "$HARNESS"
cp next/install/real-calls/*.py "$HARNESS/host/"
cd "$HARNESS/host"
sed -i 's/"--max-sessions","1"/"--max-sessions","6"/' guest.py
sed -i '/^    failed = \[\]/i\    from trial import exercise\n    exercise(Installed, BASE)\n    sys.exit(0)' installed.py
python3 patch.py
cd - >/dev/null
nix build --no-link --impure -L --expr '
let env = builtins.getEnv; stage = env "STAGE";
    store = name: builtins.storePath (env name);
    project = builtins.getFlake (env "PWD");
in import (env "HARNESS" + "/host/vm.nix") {
  pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
  candidate = store "MACHINE"; acpWorker = store "WORKER"; workerd = store "RUNTIME";
  packages = { codex = store "CODEX"; antigravity = store "ANTIGRAVITY"; };
  suite = "normal";
  binaries = builtins.path { path = stage + "/bin"; name = "guest-service"; };
  pack = builtins.path { path = stage + "/pack"; name = "session"; };
}'
