//! Build directly with rustc for wasm32-unknown-unknown.
#[unsafe(no_mangle)]
pub extern "C" fn twice(n: u32) -> u32 {
    n.wrapping_mul(2)
}
