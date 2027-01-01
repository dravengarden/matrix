#!/usr/bin/env bash
# The parts of the full gate, sourced by `check-gate`. Every lane and step of
# the gate has one line here. `all` runs each of them and a part only its own,
# so the parts together are the full gate, and a name without a line stops both.
# Parts run on different machines: a lane belongs to the part that builds what
# it reads.
gate_parts="tests rust checks"

# The part of a lane, or `every` for what each part prepares for itself.
gate_part_of() {
  case "$1" in
    claude-source-deps | release-bundles-check) echo every ;;
    # One line of check-gate that no part may leave out, see there.
    retained-worker-interface-check | failure-signals-check | failure-signals-approval-check | fmt | structure-check) echo every ;;
    docs-index-check | protocol-contract-check | typecheck | model-intel-audit) echo every ;;
    # Everything that reads the shared test graph.
    test-graph-build | test-rust-halves-check | test-rust-sources | composition-check | evals-registry-check) echo tests ;;
    test-rust-clock | test-rust-main | logs-conformance) echo tests ;;
    # The Rust builds with a directory of their own, and what reads those.
    clippy | release-sources-check | zed-check | session-rules-check | evals-stats-oracle) echo rust ;;
    test-rust-slices-build | test-rust-machine | code-adapter | provider-build-check) echo rust ;;
    provider-antigravity-check | claude-remote-scripts | claude-remote-relay | antigravity-remote-relay) echo rust ;;
    # Sources, scripts and the client.
    gate-audits | dependencies | namespace-check | public-names-check | provider-runtime-scripts) echo checks ;;
    test-web | build-web | control-plane-check | test-support | idle-sessions) echo checks ;;
    design-check | query-benchmark-check | idb-conformance-check | site-check | native-shell-check) echo checks ;;
    lint-plugins | plugin-check) echo checks ;;
    *) return 1 ;;
  esac
}

# Reads MATRIX_GATE_PART into `part`.
gate_part_check() {
  part="${MATRIX_GATE_PART:-all}"
  [[ $part == all || " $gate_parts " == *" $part "* ]] || {
    echo "MATRIX_GATE_PART=$part is no part of the gate (all $gate_parts)" >&2
    exit 2
  }
}

# Does this run include the lane? Call it in the shell of the gate itself:
# for an unknown lane it ends that shell.
ours() {
  local owner
  owner="$(gate_part_of "$1")" || {
    echo "The gate lane $1 belongs to no part: add it to tools/gate-parts.sh" >&2
    exit 2
  }
  [[ $part == all || $owner == every || $owner == "$part" ]]
}

# Runs those of the named recipes that this run includes, in one `just`.
steps() {
  local name mine=()
  for name; do
    if ours "$name"; then mine+=("$name"); fi
  done
  if ((${#mine[@]})); then just "${mine[@]}"; fi
}
