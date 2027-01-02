#!/usr/bin/env bash
# No step between our parts may give a Claude message to a program twice.
# Fakes only. Runs from next/ in the pinned shell, by itself or as part of
# `just claude-guards`. The feature opens the provider gate for these test
# binaries alone. Every test is named here, because a filter that matches
# nothing counts as success.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
if [ -z "${SESSION_FIXTURE-}" ]; then
  wasm=$(bash crates/session-core/build-wasm.sh | tail -1)
  bash packs/session/stage.sh "$wasm" "$work/session"
  SESSION_FIXTURE="$work/session"
fi
SESSION_FIXTURE=$(realpath "$SESSION_FIXTURE")
export SESSION_FIXTURE
# As the main thread of the service. Unoptimized, one long test needs over 2 MiB.
export RUST_MIN_STACK=8388608

# expect COMMAND... -- TEST...: the command succeeds and each test ran.
expect() {
  local command=() name status=0
  while [ "$1" != -- ]; do command+=("$1"); shift; done
  shift
  "${command[@]}" 2>&1 | tee "$work/log" || status=$?
  for name in "$@"; do
    grep -qE "^test (.*::)?$name \.\.\. ok$|^\(pass\) $name( \[|$)" "$work/log" ||
      { echo "claude_safety_tests: $name did not run" >&2; status=1; }
  done
  return "$status"
}
service() {
  local packages=(-p service)
  if [[ $1 == --lib ]]; then packages+=(-p service-core -p service-mcp); fi
  cargo test --locked "${packages[@]}" --features service/claude-open "$@"
}

# The page asks a side question once.
# Bun suppresses individual pass lines in agent sessions. Require the names here.
expect env -u CLAUDECODE -u AI_AGENT bun test gui/wireReplies.test.ts -t claude_safety_tests -- \
  'claude_safety_tests: losing a side answer permits only a receipt read'
expect cargo test --locked -p account-authority --test rules claude_safety_tests -- \
  claude_safety_tests_restored_settings_do_not_reopen_an_import
expect service --lib claude_safety_tests -- \
  claude_safety_tests_no_background_authority_or_substitution \
  claude_safety_tests_preferences_and_background_pass_leave_a_notice_owed \
  claude_safety_tests_side_questions_stay_closed
service_ignored() { service "$@" -- --ignored claude_safety_tests; }
expect service_ignored --lib -- claude_safety_tests_handoff_{carries_its_grant,ends_with_the_sign_out}
# The page, the service and the dispatcher against a scripted Machine.
expect service_ignored --test joined -- \
  claude_safety_tests_{page_copies_stop_at_the_receipt,no_end_anyway_even_after_cutover} \
  claude_safety_tests_hop::page_retry_and_late_copies_reach_the_endpoint_once \
  claude_safety_tests::{scoped_create_needs_its_browser,dead_resume_cannot_leave_a_wish} \
  claude_safety_tests::{exit_before_claim_never_builds_a_lease_queue,stored_person_never_authorizes_dispatch} \
  claude_safety_tests::{revocation_after_claim_stops_first_byte,stored_resume_and_expired_lease_are_not_a_click} \
  claude_safety_tests::end_needs_a_clean_turn_and_exit_proof \
  claude_safety_tests_settings::{no_setting_sends_later_alone_or_together,a_due_message_of_another_provider_is_sent}
# The worker of the same tree, against a fake ACP endpoint.
worker() {
  (cd .. && env -u MATRIX_PROVIDER_PACKAGE_PATH -u COWBOY_PROVIDER_PACKAGE_PATH \
    cargo test --locked -p cowboy --features matrix-store/machine-host --lib claude_safety_tests)
}
expect worker -- claude_safety_tests::empty_stream_is_visible_and_never_resubmitted
echo "claude_safety_tests: passed"
