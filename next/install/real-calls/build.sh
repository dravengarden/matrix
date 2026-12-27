# Run from the repository root, only with a fresh disposable output directory.
set -euo pipefail
out=$(realpath "$1")
mkdir "$out"
git archive 5094b0f29e next/crates/real-program | tar -x -C "$out"
mv "$out/next/crates/real-program" "$out/real-program"
git archive "$2" next | tar -x -C "$out"
export CARGO_BUILD_JOBS=4 CARGO_NET_OFFLINE=true
# Apply the harness's package binding to both fixture providers.
cd "$out/next"
export f=crates/service/tests/join/websocket.rs
sed -n '/^sed -i /,/^PYTHON$/p' ../real-program/host/build.sh |
  sed 's/if provider == "codex" {/if provider == "codex" || provider == "antigravity" {/' | bash -eu
sed -i 's/std::env::var("GUEST_PACKAGE")/std::env::var(if provider=="codex" {"GUEST_PACKAGE"}else{"GUEST_OTHER"})/' "$f"
sed -i 's/native::package(root)?/if provider=="codex" {native::package(root)?}else{native::named(root,provider)?}/;s/"account_id":UUID,"method":"chatgpt-subscription"/"account_id":cfg["account"]["provider_account_id"],"method":if provider=="codex" {"chatgpt-subscription"}else{"google-subscription"}/' "$f"
cat "$OLDPWD/next/install/real-calls/setup.rs" >> "$f"
mkdir "$out/bin"
sed -n '/^cargo test/,$p' ../real-program/host/build.sh | out="$out/bin" ref="$2" bash -eu
wasm=$(bash crates/session-core/build-wasm.sh | tail -1)
bash packs/session/stage.sh "$wasm" "$out/pack"
