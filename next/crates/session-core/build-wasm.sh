#!/usr/bin/env bash
# Run from next/ with a toolchain containing wasm32-unknown-unknown.
set -euo pipefail
if [[ -n "${WASM_TOOLCHAIN:-}" ]]; then
    export PATH="$WASM_TOOLCHAIN/bin:$PATH" RUSTC="$WASM_TOOLCHAIN/bin/rustc"
    # Host compiler flags can be specific to a different Rust channel.
    export RUSTC_WRAPPER= RUSTFLAGS= CARGO_ENCODED_RUSTFLAGS=
fi
target=wasm32-unknown-unknown
out=target/$target/release
cargo build --config 'build.build-dir="{workspace-root}/target"' --locked --release --target "$target" -p session-core
args=(--edition 2024 --target "$target" --crate-type cdylib -D warnings
      -L "$out/deps" -L target/release/deps --extern "session_core=$out/libsession_core.rlib"
      crates/session-core/wasm.rs)
clippy-driver "${args[@]}" --emit=metadata -o "$out/adapter.rmeta"
rustc "${args[@]}" -C opt-level=s -C strip=symbols -o "$out/session-core.wasm"
digest=$(sha256sum "$out/session-core.wasm" | cut -d' ' -f1)
mv "$out/session-core.wasm" "$out/$digest.wasm"
echo "$out/$digest.wasm"
