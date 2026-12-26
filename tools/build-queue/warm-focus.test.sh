#!/usr/bin/env bash
# In the pinned shell. Exercise Cargo itself using disposable copies of two
# existing workspace packages. No shared build directory or compiler cache.
set -euo pipefail
helper=$PWD/tools/build-queue/warm-focus
scratch=$(bash tools/gate-tmpdir.sh)
tmp=$(mktemp -d -p "$scratch")
trap 'rm -rf -- "$tmp"' EXIT
# Keep publisher and consumer intermediates inside the graph copied by save.
unset CARGO_BUILD_BUILD_DIR
export CARGO_NET_OFFLINE=true
mkdir "$tmp/source"
git archive HEAD Cargo.lock components/{evals-stats,signal-codes,store/build.rs} | tar -x -C "$tmp/source"
cd "$tmp/source"
# Use Store's actual inventory generator with a tiny library. A nested
# package makes it watch existing children individually, as in the workspace.
mv components/signal-codes/* components/store/
mkdir -p plugins/existing
echo '{}' > plugins/existing/package.json
echo 'pub const PLUGINS: &[&str] = include!(concat!(env!("OUT_DIR"), "/first_party_plugins.rs"));' >>components/store/src/lib.rs
git init -q
git config user.name fixture
git config user.email fixture@example.invalid
printf '/target/\n' >.gitignore
cat >Cargo.toml <<'MANIFEST'
[workspace]
resolver = "3"
members = ["components/evals-stats", "components/store"]
MANIFEST
cat >>components/evals-stats/Cargo.toml <<'MANIFEST'

[features]
probe = []

[dependencies.signal-codes]
path = "../store"
MANIFEST
echo 'pub const PROBE: &str = "dep0";' >>components/store/src/lib.rs
cat >>components/evals-stats/src/lib.rs <<'RUST'

#[cfg(test)]
fn root_plugin_present() -> bool {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/added/plugin.json").exists()
}

#[test]
fn warm_focus_probe() {
    assert_eq!(signal_codes::PLUGINS.len(), usize::from(root_plugin_present()));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../marker");
    let observed = format!("src0 {} {} {} {} {}",
        signal_codes::PROBE, cfg!(feature = "probe"), env!("PROBE_VALUE"),
        env!("PROBE_COMPILER"), std::fs::read_to_string(root).unwrap());
    assert_eq!(observed, std::env::var("EXPECTED").unwrap());
    println!("observed {observed}");
}
RUST
mkdir -p components/evals-stats/watched/inputs
echo fixture > components/evals-stats/watched/inputs/value
cat >components/evals-stats/build.rs <<'RUST'
fn main() {
    println!("cargo:rerun-if-changed=watched");
}
RUST
printf base > marker
cargo metadata --offline --format-version 1 >/dev/null
git add .
git commit -qm base
base=$(git rev-parse HEAD)
git worktree add -q --detach "$tmp/publisher" "$base"

# A second compiler identity, using the pinned compiler as its backend.
# The wrapper changes the embedded value without changing the input to Cargo.
cat >"$tmp/compiler" <<'SH'
#!/usr/bin/env bash
set -eo pipefail
if [[ $1 == -vV ]]; then
    rustc -vV | sed 's/^commit-hash: .*/commit-hash: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/'
else
    PROBE_COMPILER=alternate exec rustc "$@"
fi
SH
chmod +x "$tmp/compiler"
export PROBE_VALUE=env0 PROBE_COMPILER=original
build=(cargo test --offline --locked --workspace --lib --target-dir target/test-graph)
args=(warm_focus_probe -- --exact --nocapture)
export EXPECTED="src0 dep0 false env0 original base"
(cd "$tmp/publisher"; "${build[@]}" "${args[@]}"; "$helper" save "$tmp/seed")
printf branch > marker
git commit -qam marker
tip=$(git rev-parse HEAD)

check() (
    mode=$1
    export EXPECTED="$2 branch"
    shift 2
    git worktree add -q --detach "$tmp/branch-$mode" HEAD
    cd "$tmp/branch-$mode"
    "$helper" run "$tmp/seed" "${build[@]}" "$@" "${args[@]}" >"$tmp/$mode.log" 2>&1 ||
        { cat "$tmp/$mode.log"; exit 1; }
    if [[ $mode == unchanged ]]; then
        if grep -q 'Compiling ' "$tmp/$mode.log"; then cat "$tmp/$mode.log"; exit 1; fi
    else
        grep -q 'Compiling matrix-evals-stats ' "$tmp/$mode.log"
    fi
    grep '^observed ' "$tmp/$mode.log" | sed "s/^/$mode /"
)
check unchanged "src0 dep0 false env0 original"
sed -i 's/src0/src1/' components/evals-stats/src/lib.rs
git commit -qam source
check source "src1 dep0 false env0 original"
# Reuse the very same branch copy after moving its tip.
(
    git -C "$tmp/branch-unchanged" checkout -q --detach "$(git rev-parse HEAD)"
    cd "$tmp/branch-unchanged"
    export EXPECTED="src1 dep0 false env0 original branch"
    "$helper" run "$tmp/seed" "${build[@]}" "${args[@]}" >"$tmp/moved.log" 2>&1 ||
        { cat "$tmp/moved.log"; exit 1; }
    grep '^observed ' "$tmp/moved.log" | sed 's/^/moved /'
)
git switch --detach -q "$tip"
mkdir plugins/added
echo '{}' > plugins/added/plugin.json
git add plugins/added
git commit -qm plugin
check plugin "src0 dep0 false env0 original"
git switch --detach -q "$tip"
sed -i 's/dep0/dep1/' components/store/src/lib.rs
git commit -qam dependency
check dependency "src0 dep1 false env0 original"
grep -q 'Compiling signal-codes ' "$tmp/dependency.log"
git switch --detach -q "$tip"
check feature "src0 dep0 true env0 original" --features matrix-evals-stats/probe
PROBE_VALUE=env1 check environment "src0 dep0 false env1 original"
RUSTC="$tmp/compiler" check compiler "src0 dep0 false env0 alternate"
export EXPECTED="src0 dep0 false env0 original branch"
"${build[@]}" "${args[@]}" >"$tmp/clean.log" 2>&1 || { cat "$tmp/clean.log"; exit 1; }
diff <(grep '^observed ' "$tmp/clean.log") <(grep '^observed ' "$tmp/unchanged.log")
echo 'clean and seeded results agree'
