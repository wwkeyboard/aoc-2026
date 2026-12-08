//! Roux: a small Clojure-flavoured Lisp for Advent of Code.
//!
//! The pieces, in the order a program meets them:
//!
//! - `reader`   turns text into values (code is data)
//! - `interp`   expands macros and evaluates values
//! - `builtins` the functions written in Rust
//! - `prelude.roux` the functions and macros written in Roux itself
//! - `printer`  turns values back into text

pub mod builtins;
pub mod env;
pub mod error;
pub mod interp;
pub mod printer;
pub mod reader;
pub mod seq;
pub mod value;

pub use error::Error;
pub use interp::Interp;
pub use printer::{display_str, pr_str};
pub use value::Value;

/// Stack size for the thread that runs Roux code. Non-tail recursion (a
/// depth-first search, say) uses the Rust stack, so give it plenty.
pub const STACK_SIZE: usize = 1024 * 1024 * 1024;

/// Run `f` on a thread with a large stack and wait for its result. Code
/// running there gets a clean "recursion too deep" error instead of a crash
/// when it gets near the end of the stack.
pub fn with_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || {
            let marker = 0u8;
            let base = &marker as *const u8 as usize;
            interp::set_stack_limit(base.saturating_sub(STACK_SIZE - 64 * 1024 * 1024));
            f()
        })
        .expect("couldn't start the interpreter thread")
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e))
}
