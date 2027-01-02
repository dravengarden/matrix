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
# As the main thread of the service. Unoptimized, one long test needs over 2 MiB.
export RUST_MIN_STACK=8388608
if [ "${1-}" = --breaks ]; then
  python3 crates/service/test-claude-open-breaks.py "$stage/copy"
  exit
fi
run() {
  local packages=(-p service)
  if [[ $1 == --lib ]]; then packages+=(-p service-core -p service-mcp); fi
  cargo test --locked "${packages[@]}" --features service/claude-open "$@"
}
guards() {
  run --lib -- --skip claude_safety_tests person_send:: protected::
  run --test joined -- --ignored --skip claude_safety_tests person_send::
  bash crates/service/tests/claude_safety_tests/run.sh
}
extended() {
  python3 -B plugins/claude-code/source_test.py
  cargo test --locked -p account-authority
  cargo test --locked -p machine-floor --lib a_second_host_never_serves_anthropic
  (cd .. && node --import ./tools/register-memory-client.mjs --test --test-reporter=tap \
    --test-name-pattern "background work off" plugins/claude-code/runtime/{launch,context-mod,native-cycle,tools}.test.mjs)
  run --lib
  run --lib -- --ignored claude_safety_tests_handoff
  run --test host
  run --test joined -- --ignored --skip recovery
  run --test host -- --ignored websocket::
}
case "${1-}" in
  --guards) suite=guards ;;
  "") suite=extended ;;
  *) exit 2 ;;
esac
# Run outside a pipeline so errexit applies to every individual command.
trap 'cat "$stage/results"; rm -rf -- "$stage"' EXIT
"$suite" >"$stage/results" 2>&1
cat "$stage/results"
trap 'rm -rf -- "$stage"' EXIT
python3 -B crates/service/check_guards.py "$suite" "$stage/results"
