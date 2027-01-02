#!/usr/bin/env bash
# Run from next/ with a toolchain containing wasm32-unknown-unknown.
set -euo pipefail
if [[ -n "${WASM_TOOLCHAIN:-}" ]]; then
    export PATH="$WASM_TOOLCHAIN/bin:$PATH" RUSTC="$WASM_TOOLCHAIN/bin/rustc"
    # Host compiler flags can be specific to a different Rust channel.
    export RUSTC_WRAPPER= RUSTFLAGS= CARGO_ENCODED_RUSTFLAGS=
fi
# Apply the same mappings to dependencies and the separately compiled adapter.
# Rust uses the last matching prefix. Cargo home can be inside the checkout.
cargo_home=${CARGO_HOME:-$HOME/.cargo}
remap=("--remap-path-prefix=$HOME=home"
       "--remap-path-prefix=$(pwd -P)=workspace"
       "--remap-path-prefix=$(realpath "$cargo_home")=cargo"
       "--remap-path-prefix=$cargo_home=cargo")
# Use Cargo's unit separator so paths containing spaces remain a single flag.
encoded=${CARGO_ENCODED_RUSTFLAGS-}
if [[ ! -v CARGO_ENCODED_RUSTFLAGS ]]; then
    encoded=${RUSTFLAGS:-}
    encoded=${encoded// /$'\x1f'}
fi
for flag in "${remap[@]}"; do
    encoded+=${encoded:+$'\x1f'}$flag
done
export CARGO_ENCODED_RUSTFLAGS="$encoded"
target=wasm32-unknown-unknown
out=target/$target/release
# From outside, because .cargo/config.toml is for the nightly of development builds.
manifest=$PWD/Cargo.toml
(cd / && cargo build --config 'build.build-dir="{workspace-root}/target"' --locked --release --target "$target" \
    --manifest-path "$manifest" -p session-core)
args=("${remap[@]}" --edition 2024 --target "$target" --crate-type cdylib -D warnings
      -L "$out/deps" -L target/release/deps --extern "session_core=$out/libsession_core.rlib"
      crates/session-core/wasm.rs)
clippy-driver "${args[@]}" --emit=metadata -o "$out/adapter.rmeta"
rustc "${args[@]}" -C opt-level=s -C strip=symbols -o "$out/session-core.wasm"
for prefix in "$HOME" "$cargo_home" "$(realpath "$cargo_home")" "$(pwd -P)"; do
    if LC_ALL=C grep -aFq -- "$prefix/" "$out/session-core.wasm"; then
        echo "Wasm contains a local build path" >&2
        exit 1
    fi
done
digest=$(sha256sum "$out/session-core.wasm" | cut -d' ' -f1)
mv "$out/session-core.wasm" "$out/$digest.wasm"
echo "$out/$digest.wasm"
