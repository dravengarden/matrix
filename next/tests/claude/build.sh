# Run from the checkout in the pinned shell. OUT is an empty private directory.
set -euo pipefail
out=$(realpath "$1")
test -d "$out" && test -z "$(ls -A "$out")" || exit 1
work=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf "$work"' EXIT
git archive a6c2fce6bdc2812885bc09eef5542f3047226705 next/crates/real-program | tar -xC "$work"
ln -s "$PWD/next/crates/ledger" "$work/next/crates/ledger"
harness=$work/next/crates/real-program
# Run the existing build helper with the harness rooted at the pinned copy.
# The account fixture names its program by a path since that pin.
python3 - "$harness" "$work/build" <<'PY'
import sys
harness, out = sys.argv[1:]
text = open(harness + "/host/build.sh").read()
for old, new in {
    "p=$PWD/next/crates/real-program": "p=" + harness,
    "s/Command::new(BIN)/": r's/Path::new(BIN)/Path::new("\/etc\/as-service")/;s/Command::new(BIN)/',
}.items():
    if text.count(old) != 1:
        raise SystemExit("review changed harness: " + old)
    text = text.replace(old, new)
open(out, "w").write(text)
PY
bash "$work/build" HEAD "$out"
mkdir "$work/source"
git archive HEAD next | tar -xC "$work/source" --strip-components=1
cd "$work/source"
python3 tests/claude/instrument.py "$work"
export CARGO_PROFILE_DEV_CODEGEN_BACKEND=llvm CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=cc # as tools/with-llvm
export CARGO_RESOLVER_FEATURE_UNIFICATION=selected CARGO_BUILD_FINGERPRINT=mtime
cargo clippy --offline --locked -p service -p service-core -p service-mcp -p account-authority -p machine-floor --tests -- -D warnings
binary() {
    local name=$1
    shift
    cargo test --offline --locked --no-run --message-format=json-render-diagnostics "$@" >"$work/artifacts"
    python3 - "$work/artifacts" "$out/$name" "$name" <<'PY'
import json, shutil, sys
rows = (json.loads(line) for line in open(sys.argv[1]))
exe, = [row["executable"] for row in rows if row.get("executable")
        and row["profile"]["test"] and row["target"]["name"] == ("service_core" if sys.argv[3] == "service_tests" else sys.argv[3])]
shutil.copy(exe, sys.argv[2])
PY
}
binary machine_floor -p machine-floor --lib
binary rules -p account-authority --test rules
binary service_tests -p service-core --lib
# The timed edit lives only in this scratch copy.
sed -i 's/agent create accepted/agent session create accepted/' crates/service-core/src/join/provider.rs
time cargo test --offline --locked -p service-core --lib execution::
