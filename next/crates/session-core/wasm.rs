//! Synchronous single-instance adapter for the session Pack.
use std::cell::RefCell;

#[derive(Default)]
struct Buffers {
    input: Vec<u8>,
    output: Vec<u8>,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = RefCell::default();
}

// SAFETY: the standalone module exclusively defines these three ABI exports.
// No caller-supplied pointer is ever dereferenced.
#[unsafe(no_mangle)]
pub extern "C" fn alloc(len: u32) -> u32 {
    BUFFERS.with_borrow_mut(|b| {
        b.output.clear();
        b.input.clear();
        if !(1..=131_072).contains(&len) {
            return u32::MAX;
        }
        b.input.resize(len as usize, 0);
        b.input.as_mut_ptr() as u32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn decide(ptr: u32, len: u32) -> u32 {
    BUFFERS.with_borrow_mut(|b| {
        b.output.clear();
        if ptr != b.input.as_ptr() as u32 || len == 0 || len as usize != b.input.len() {
            return 0;
        }
        let answer = session_core::decide(&b.input);
        b.input.clear();
        let Some(bytes) = answer else { return 0 };
        b.output = bytes;
        b.output.as_ptr() as u32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn result_len() -> u32 {
    BUFFERS.with_borrow(|b| b.output.len() as u32)
}
