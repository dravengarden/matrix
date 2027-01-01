#!/bin/bash
# mac-matrix only, in a disposable public source snapshot. Test signatures and loopback service only.
set -euo pipefail
[[ $(uname -s) == Darwin && $(uname -m) == arm64 && ${1:-} == mac-matrix ]] || exit 2
cd "$(dirname "$0")/../../.."
probe=$PWD/nix/next-machine-copy/mac
[[ -z ${NEXT_CHECKOUT_WRITER_REVISION:-} ]] || exit 2
scratch=$(mktemp -d "${TMPDIR:-/var/tmp}/next-machine.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/src" "$scratch/worker"
# Keep patching out of the checkout and reuse the sandbox task's Cargo cache.
tar --exclude='./.git' --exclude='./target' --exclude='node_modules' -cf - . |
    tar -C "$scratch/src" -xf -
cp -R "$scratch/src/." "$scratch/worker/"
cd "$scratch/src"
delta=nix/next-machine-copy
for change in copy questions checkout person-only pauses; do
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
# This probe uses a disposable project and no remote Git credentials.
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
project_lock() {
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
        # Two cardea-core revisions share a name and version. Cargo qualifies
        # those edges with the source URL, omitting the resolved commit fragment.
        source = re.search(r'(?m)^source = "([^"#]+)', head)
        key = (name, version, f"({source.group(1)})" if source else "")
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
}
project_lock
export CARGO_PROFILE_RELEASE_STRIP=symbols CARGO_PROFILE_RELEASE_OPT_LEVEL=s
cargo build --release --locked --no-default-features --features machine-host \
    --jobs 4 -p matrix-machine --bin matrix-machine
bin=$scratch/next-machine-copy
cp "$CARGO_TARGET_DIR/release/matrix-machine" "$bin"
lipo -verify_arch arm64 "$bin"
codesign --force --options runtime --sign - "$bin"
codesign --verify --strict --verbose=2 "$bin"

# Use a second source tree: worker features must not affect the resident.
cd "$scratch/worker"
for change in worker paid; do
    patch -p1 -F 0 -t < "$delta/$change.patch"
done
cp "$delta/quota.rs" src/acp_quota.rs
# The packer checks the approved byte digests and slices the six shared files
# before upload. Wire those items into the worker without the server.
python3 -I - <<'PYTHON'
from pathlib import Path


def append(path, text):
    with open(path, "a") as fp:
        fp.write("\n" + text + "\n")


append("src/lib.rs", """
pub mod acp;
pub mod acp_memory;
pub mod acp_wrap_up;
#[path="../components/store/src/agent_model.rs"] pub mod agent_model;
pub mod agent_sink;
#[path="../components/store/src/artifacts/echo.rs"] pub mod artifacts;
#[path="../components/store/src/context_rollover.rs"] pub mod context_rollover;
pub mod native_configuration;
pub mod observability;
#[path="../components/store/src/prompt_origin.rs"] pub mod prompt_origin;
pub mod provider;
pub mod worker;
pub mod worker_execution;
pub mod worker_telemetry;
pub mod send_delivery {pub use crate::runtime_wire::DeliveryTarget;}
#[path="../components/store/src/store/cache_events/model.rs"] pub mod event_model;
#[path="../components/store/src/store/cache_events/collector/passive.rs"] mod passive;
pub struct Capture;
pub mod store {pub mod cache_events {pub use crate::{Capture,event_model::{Attempt,UPDATE}};}}
""")
append('src/observability.rs','use std::sync::OnceLock;')
append('components/store/src/context_rollover.rs','use serde_json::Value;')
manifest=Path('Cargo.toml')
manifest.write_text(manifest.read_text().replace('machine-host = [','machine-host = [\n  "dep:agent-client-protocol",\n  "dep:tokio-util",'))


def replace(file, before, after):
    p = Path(file)
    text = p.read_text()
    assert before in text, file
    p.write_text(text.replace(before, after))



# Only in this worker copy. As in the standard full worker build, containment
# is a Machine-only module, and the worker uses the full plugin launch table.
replace('src/cgroup.rs','#[cfg(feature = "machine-host")]','#[cfg(feature = "full")]')
replace('components/store/src/plugin_runtime_args.rs','#[cfg(feature = "full")]','')
replace('src/logs/wait_cache.rs','#[cfg(feature = "full")]\npub fn record_notice_receipt','pub fn record_notice_receipt')
replace('components/store/src/store/cache_events/collector/passive.rs','mod limits;', '#[path="passive/limits.rs"] mod limits;')
PYTHON
project_lock
cargo build --release --locked --no-default-features --features machine-host \
    --jobs 4 -p cowboy --bin matrix-acp-worker
worker=$scratch/matrix-acp-worker
cp "$CARGO_TARGET_DIR/release/matrix-acp-worker" "$worker"
unset CODE_SIGN_IDENTITY
codesign --force --options runtime --sign - "$worker"
sha=$(shasum -a 256 "$worker" | cut -d ' ' -f1)
# Bind the candidate to its pre-signing bytes. Activation needs a separate signed receipt.
generation=worker-${sha:0:20}
out=$scratch/package
if bash "$probe/stage.sh" "$bin" "$worker" "${sha//?/0}" "$generation" "$out"; then
    exit 1
fi
[[ ! -e "$out" ]]
bash "$probe/stage.sh" "$bin" "$worker" "$sha" "$generation" "$out"
cmp "$worker" "$out/matrix-acp-worker"
cmp "$probe/../../../packaging/xyz.stormbird.matrix-machine.plist" "$out/template.plist"
(cd "$out" && shasum -a 256 -c SHA256SUMS && cat SHA256SUMS)
"$out/matrix-acp-worker" --check-capability local-mcp-v1
python3 -IB "$probe/enroll.py" "$out/next-machine-copy" "$CARGO_HOME/$wheel"
mv "$out" "${PACKAGE_DIR:?}"
