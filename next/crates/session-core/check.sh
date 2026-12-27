#!/usr/bin/env bash
# Run from next/ once the workspace dependencies are ready.
set -euo pipefail
core=crates/session-core
if [[ ${1:-} != --wasm-only ]]; then
    bash "$core/generate.sh" --check
    cargo fmt -p session-core --check
    cargo clippy --locked -p session-core --all-targets -- -D warnings
    cargo test --locked -p session-core
fi
rustfmt --edition 2024 --check "$core/wasm.rs"
wasm=$(bash "$core/build-wasm.sh")
echo "$wasm"
node "$core/tests/replay.mjs" "$wasm"

# Run the same Pack stories with the actual module in place of the double.
tmp=$(mktemp -d target/session-stories.XXXXXX)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/packs"
cp -R contract "$tmp/"
cp -R packs/session "$tmp/packs/"
cat >"$tmp/packs/session/tests/fake.ts" <<'TS'
import { wasm } from "../core.ts";
const path = process.env["SESSION_TEST_MODULE"];
if (path === undefined) throw new Error("missing module");
export const fake = wasm(new WebAssembly.Module(await Bun.file(path).arrayBuffer()));
TS
SESSION_TEST_MODULE="$PWD/$wasm" bun test "./$tmp/packs/session/tests/story.test.ts"
