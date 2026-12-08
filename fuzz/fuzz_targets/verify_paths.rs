#![no_main]
//! Every entry point gives the same result for the same bytes: the buffer,
//! the push stream at random splits (1-byte and empty feeds included), the
//! reader over the buffer and over a reader that returns short reads and
//! `Interrupted`, a real file by path, and the whole-input Validate API,
//! which also agrees with Verify outside the checksum layer (Tools#212 G1
//! follow-up, Tools#215). The property is shared with the engine's
//! `tests/entry_points.rs`.
//!
//! Input: a selector byte (container = byte % 7; mode = byte / 7 % 3:
//! Verify, Validate, whole-input Validate), three bytes seeding the split
//! points and read lengths, then the data.
#[path = "../../crates/fair-bioheaders-tools/tests/differential/mod.rs"]
mod differential;

use differential::{CONTAINERS, MODES, check};
use fair_bioheaders_tools::Engine;
use libfuzzer_sys::fuzz_target;
use std::path::PathBuf;
use std::sync::OnceLock;

static ENGINE: OnceLock<Engine> = OnceLock::new();
static FILE: OnceLock<PathBuf> = OnceLock::new();

fuzz_target!(|input: &[u8]| {
    let [selector, a, b, c, data @ ..] = input else {
        return;
    };
    let container = CONTAINERS[usize::from(*selector) % CONTAINERS.len()];
    let mode = MODES[usize::from(*selector) / CONTAINERS.len() % MODES.len()];
    let seed = u64::from_le_bytes([*a, *b, *c, *selector, 0, 0, 0, 0]);
    let engine = ENGINE.get_or_init(|| Engine::new().unwrap());
    // One scratch file per process (parallel jobs are separate processes).
    let file = FILE.get_or_init(|| {
        std::env::temp_dir().join(format!("fh-fuzz-verify-paths-{}", std::process::id()))
    });
    check(engine, mode, container, data, seed, file);
});
