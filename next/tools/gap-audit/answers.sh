#!/usr/bin/env bash
# answers.sh OUT [PAGE]: asks the page of the real new service for everything the
# legacy page knows and compares it with answers.json. No network, no account.
# Run it in the shell of the repository. CADDY names a Caddy program.
# SESSION_FIXTURE is a staged session Pack. Without it one is built, which needs
# the Wasm target (WASM_TOOLCHAIN, see crates/session-core/build-wasm.sh).
# PAGE is a page that page.sh built, by default the page of this checkout.
set -euo pipefail
: "${CADDY:?names a Caddy program}"
cd "$(dirname "$0")/../.."
mkdir -p "$1"; out=$(realpath "$1"); page=${2:-}
work=$(mktemp -d); trap 'chmod -R u+w "$work"; rm -rf "$work"' EXIT
if [[ ! $page ]]; then page=$work/page; bash tools/gap-audit/page.sh "$page" >"$out/page.log" 2>&1; fi
if [[ ! ${SESSION_FIXTURE:-} ]]; then
  SESSION_FIXTURE=$work/session
  bash packs/session/stage.sh "$(bash crates/session-core/build-wasm.sh | tail -1)" "$SESSION_FIXTURE"
fi
bash tools/with-c-cache cargo build --locked -p service --all-features --bin service
host=$(bash tools/with-c-cache cargo test --locked -p service --all-features --test host --no-run 2>&1 | sed -n 's/.*Executable.*(\(.*\))$/\1/p')
python3 -B tools/gap-audit/inventory.py .. >"$work/inventory.json"
PAGE=$(realpath "$page") HOST_TEST=$host SERVICE=$(realpath "${CARGO_TARGET_DIR:-target}/debug/service") \
  SESSION_FIXTURE=$SESSION_FIXTURE OFFERS=$PWD/tools/gap-audit/offers.json ROWS=$PWD/tools/gap-audit/children.py \
  SLOW_SESSIONS=6 SLOW_PROMPTS=1 SLOW_RESUME="1 2 3" SLOW_FAMILY=1 SLOW_NEVER=5 \
  bash tools/gap-audit/stand.sh "$out" tools/gap-audit/answers.mts "$work/inventory.json"
python3 -B tools/gap-audit/answers.py .. "$out/observed.json"
