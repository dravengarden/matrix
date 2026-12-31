#!/bin/bash
# mac-matrix only, in a disposable public source snapshot. Enrollment test only.
set -euo pipefail
[[ $(uname -s) == Darwin && $(uname -m) == arm64 && ${1:-} == mac-matrix ]] || exit 2
cd "$(dirname "$0")/../../.."
probe=$PWD/nix/next-machine-copy/mac
[[ -z ${NEXT_CHECKOUT_WRITER_REVISION:-} ]] || exit 2
scratch=$(mktemp -d "${TMPDIR:-/var/tmp}/next-machine.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/src"
# Keep patching out of the checkout and reuse the sandbox task's Cargo cache.
tar --exclude='./.git' --exclude='./target' --exclude='node_modules' -cf - . |
    tar -C "$scratch/src" -xf -
cd "$scratch/src"
delta=nix/next-machine-copy
for change in copy questions checkout person-only; do
    if [[ $change == checkout ]]; then
        # BSD patch treats a hunk with no leading context as a file-start edit.
        # Anchor it to the function entry, not the identical later cleanup check.
        sed '/^@@ -138,2 +138,7 @@$/c\
@@ -137,3 +137,8 @@\
     ) -> Result<Option<Vec<PathBuf>>> {
' "$delta/$change.patch" > "$scratch/anchored.patch"
        patch -p1 -F 0 -t < "$scratch/anchored.patch"
        python3 -I - <<'PYTHON'
from pathlib import Path
body = Path("components/machine/src/machine_broker/deleted_session_cleanup.rs").read_text()
body = body.split("async fn reclaim_after_exit(", 1)[1]
if not (body.index('if id.starts_with("n-")') < body.index("if let Some(target) = reclaim")
        < body.index("cleanup_build_artifacts")):
    raise SystemExit("misplaced cleanup guard")
PYTHON
    else
        patch -p1 -F 0 -t < "$delta/$change.patch"
    fi
done
cp "$delta"/{checkout,isolated}.rs components/machine/src/machine_cli/
cat "$delta/retire.rs" >>components/store/src/session_workspace/reclaim.rs
cat "$delta/terminal.rs" >>components/machine/src/machine_broker/deleted_session_cleanup.rs
# This probe has no checkout writer, worker or Git transport. No project is attached.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$scratch/target}"
# No inherited git login. A private dependency must stop the check.
unset SSH_AUTH_SOCK SSH_AGENT_PID GIT_ASKPASS SSH_ASKPASS GIT_CONFIG_COUNT
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_TERMINAL_PROMPT=0
export GIT_ALLOW_PROTOCOL=https CARGO_NET_GIT_FETCH_WITH_CLI=true
export CARGO_HOME="$(dirname "$CARGO_TARGET_DIR")/machine-cargo"
mkdir -p "$CARGO_HOME"
fetch() {
    local url=$1 sha=$2 file=$CARGO_HOME/$2
    if [[ ! -f $file ]]; then
        curl --proto '=https' --proto-redir '=https' -fsSL --max-time 90 "$url" -o "$file.part"
        printf '%s  %s\n' "$sha" "$file.part" | shasum -a 256 -c - >/dev/null
        mv "$file.part" "$file"
    fi
    printf '%s  %s\n' "$sha" "$file" | shasum -a 256 -c - >/dev/null
}
# Official aarch64-apple-darwin xz digests from channel-rust-nightly.toml.
date_pin=2026-12-18
grep -Fxq "channel = \"nightly-$date_pin\"" rust-toolchain.toml
prefix=$CARGO_HOME/nightly-$date_pin
component() {
    local name=$1-nightly-aarch64-apple-darwin
    fetch "https://static.rust-lang.org/dist/$date_pin/$name.tar.xz" "$2"
    if [[ ! -f $prefix/.$2 ]]; then
        tar -xf "$CARGO_HOME/$2" -C "$scratch"
        bash "$scratch/$name/install.sh" --prefix="$prefix" --disable-ldconfig
        touch "$prefix/.$2"
    fi
}
component rustc 9fd5b9b6c1bffa61751f5ba6fa28f91a9967950338332fa8c500bd398c31275c
component rust-std 732b9edc085359992421343baf0002a54aa393e7f8a98640cb90523061f4dfe1
component cargo 4d1470ad222a203fec3c27a262ba372dde83d8209424ca106a6eec401cc95bda
export PATH="$prefix/bin:$PATH"
wheel=f7a866fbc1e97b5c617ee4116daaa09b722101d4a3c170c787450ba409f9736f
fetch https://files.pythonhosted.org/packages/fa/a8/5b41e0da817d64113292ab1f8247140aac61cbf6cfd085d6a0fa77f4984f/websockets-15.0.1-py3-none-any.whl "$wheel"
# Cargo resolves unrelated server members even for a single binary. Project the
# lock down by deletion only. No resolver update, private checkout or substitute.
python3 -I - <<'PYTHON'
import re
from pathlib import Path
for root in (".", "components/cli", "components/store", "components/server-auth",
             "components/server-runtime"):
    manifest = Path(root) / "Cargo.toml"
    text = manifest.read_text()
    text = re.sub(r'(?m)^  "dep:cardea-[a-z-]+",\n', '', text)
    text = re.sub(r'(?m)^cardea-[a-z-]+ = .*\n', '', text)
    text = text.replace("[profile.dev.package.cardea-core]\nopt-level = 3\n", "")
    manifest.write_text(text)
lock = Path("Cargo.lock")
import subprocess

# Cargo may shorten formerly ambiguous dependency names and prune features
# no remaining member needs. Resolve metadata only, then validate every edge
# and source before compiling anything.
original = lock.read_text()
subprocess.run(["cargo", "tree", "--no-default-features", "--features", "machine-host",
                "-p", "matrix-machine", "--depth", "0"], check=True)


def graph(text):
    units = {}
    for block in text.split("[[package]]")[1:]:
        head, _, deps = block.strip().partition("dependencies = [")
        name, version = re.match(r'name = "([^"]+)"\nversion = "([^"]+)"', head).groups()
        key = (name, version)
        if key in units:
            raise ValueError("ambiguous package source")
        units[key] = (head.strip(), re.findall(r'(?m)^ "([^"]+)",$', deps))
    for key, (identity, deps) in units.items():
        edges = set()
        for dep in deps:
            parts = dep.split()
            match, = [k for k in units if k[:len(parts)] == tuple(parts)]
            edges.add(match)
        yield key, (identity, edges)


allowed = dict(graph(original))
for key, (identity, edges) in graph(lock.read_text()):
    if (key not in allowed or identity != allowed[key][0] or not edges <= allowed[key][1]
            or key[0].startswith("cardea-")):
        raise ValueError("not a subset of the pinned graph: " + str(key))

PYTHON
CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked --no-default-features --features machine-host \
    --jobs 2 -p matrix-machine --bin matrix-machine
bin=$scratch/next-machine-copy
cp "$CARGO_TARGET_DIR/debug/matrix-machine" "$bin"
lipo -verify_arch arm64 "$bin"
codesign --force --options runtime --sign - "$bin"
codesign --verify --strict --verbose=2 "$bin"
python3 -IB "$probe/enroll.py" "$bin" "$CARGO_HOME/$wheel"
