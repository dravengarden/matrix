#!/usr/bin/env bash
set -euo pipefail
tmp=$(mktemp -d -p "$(bash tools/gate-tmpdir.sh)")
trap 'rm -rf "$tmp"' EXIT
d=$PWD/tools/build-queue/graph-queue
mkdir "$tmp/bin"
export PATH="$d:$tmp/bin:$PATH" TMPDIR="$tmp" TESTROOT="$tmp"
cat >"$tmp/bin/cargo" <<'EOF'
#!/usr/bin/env bash
set -eu
[[ "$1" == test && "$2" == --no-run ]]
"$RUSTC_WRAPPER" true --crate-name matrix_server_runtime
EOF
cat >"$tmp/bin/sccache" <<'EOF'
#!/usr/bin/env bash
[[ $RUSTC_WRAPPER == sccache && "$1" == true && "$3" == matrix_server_runtime ]] || exit 2
touch "$TESTROOT/ran"
exit 42
EOF
chmod +x "$tmp/bin/"*
export RUSTC_WRAPPER=sccache
export GATE_CGROUP_ROOT="$tmp" GATE_CGROUP_FILE="$tmp/cgroup"
echo '0::/build/job' >"$GATE_CGROUP_FILE"
cdgroup=$tmp/build
mkdir -p "$cdgroup/job"
echo 'anon 0' >"$cdgroup/job/memory.stat"
echo 21474836480 >"$cdgroup/memory.high"
echo 'full avg10=46.02 avg60=0' >"$cdgroup/memory.pressure"
echo 'anon 0' >"$cdgroup/memory.stat"
timeout 10 cargo test --no-run >"$tmp/log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :; rm -rf "$tmp"' EXIT
for i in {1..200}; do grep -q waiting "$tmp/log" && break; kill -0 "$pid" 2>/dev/null || break; sleep .01; done
if ! grep -q waiting "$tmp/log"; then cat "$tmp/log"; echo "did not wait"; exit 1; fi
# Replace complete samples atomically, as if reading the cgroup files.
sample() {
  echo "$2" >"$cdgroup/new"
  mv "$cdgroup/new" "$cdgroup/$1"
}
sample memory.stat 'anon 7000000000'
sample memory.pressure 'full avg10=0.00 avg60=0'
sleep 2.2
[[ ! -f "$tmp/ran" ]]
sample memory.stat 'anon 0'
rc=0; wait "$pid" || rc=$?
trap 'rm -rf "$tmp"' EXIT
[[ $rc == 42 && -f "$tmp/ran" ]]
echo 'pressure, occupied memory, wrapper chain and status passed'

# A compiler running without a cache must not wait on its own job's pages.
unset RUSTC_WRAPPER
echo 'anon 3000000000' >"$cdgroup/job/memory.stat"
echo 'anon 3000000000' >"$cdgroup/memory.stat"
cat >"$tmp/bin/cargo" <<'EOF'
#!/usr/bin/env bash
set -eu
[[ ! -v MAKEFLAGS && ! -v CARGO_MAKEFLAGS && ! -v MFLAGS ]]
"$RUSTC_WRAPPER" bash -c '[[ ! -v RUSTC_WRAPPER && ! -v GRAPH_CACHE ]]' compiler --crate-name matrix_server_runtime
EOF
MAKEFLAGS=outer CARGO_MAKEFLAGS=outer MFLAGS=outer timeout 5 cargo test --no-run
