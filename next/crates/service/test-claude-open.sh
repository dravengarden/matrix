#!/usr/bin/env bash
# The suite of a build whose provider gate is open. Only fakes take part.
# Run from next/ in the pinned shell with the Wasm target available.
# With --breaks each rule is removed in a copy, and its test must fail.
set -euo pipefail
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
wasm=$(bash crates/session-core/build-wasm.sh | tail -1)
bash packs/session/stage.sh "$wasm" "$stage/session"
export SESSION_FIXTURE="$stage/session"
if [ "${1-}" = --breaks ]; then
  python3 crates/service/test-claude-open-breaks.py "$stage/copy"
  exit
fi
profiles() { python3 -B crates/service/guard_profiles.py "$1" "${receipts[@]}"; }
receipts=()
guards() {
  profiles guards
  bash crates/service/tests/claude_safety_tests/run.sh --external
}
extended() {
  python3 -B plugins/claude-code/source_test.py
  cargo test --locked -p account-authority -- the_protected_account_has_no_automatic_use a_returned_sign_in_counts_again_only_after_a_whole_new_handover --exact
  cargo test --locked -p machine-floor --lib a_second_host_never_serves_anthropic
  (cd .. && node --import ./tools/register-memory-client.mjs --test --test-reporter=tap \
    --test-name-pattern "background work off" plugins/claude-code/runtime/{launch,context-mod,native-cycle,tools}.test.mjs)
  profiles extended
}
case "${1-}" in
  --guards) suites=(guards) ;;
  --release-guards) suites=(guards); receipts=("$2") ;;
  --after-guards)
    python3 -B crates/service/check_guards.py guards "$2/claude-guards.log"
    suites=(extended); receipts=("$2") ;;
  "") suites=(guards extended) ;;
  *) exit 2 ;;
esac
for suite in "${suites[@]}"; do
  trap 'cat "$stage/results"; rm -rf -- "$stage"' EXIT
  "$suite" >"$stage/results" 2>&1
  cat "$stage/results"
  trap 'rm -rf -- "$stage"' EXIT
  python3 -B crates/service/check_guards.py "$suite" "$stage/results"
done
