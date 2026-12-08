#![no_main]
//! Every entry point gives the same result for the same bytes: the buffer,
//! the push stream at random splits (1-byte and empty feeds included), the
//! reader over the buffer, over a reader that returns short reads and
//! `Interrupted` and over one that fails part way, a real file by path, and
//! the whole-input Validate API, which also agrees with Verify outside the
//! checksum layer (Tools#212 G1 follow-up, Tools#215). The property is
//! shared with the engine's `tests/entry_points.rs`.
//!
//! Input (0-based offsets):
//! - byte 0, the selector: container = byte % 7; mode = byte / 7 % 3
//!   (Verify, Validate, whole-input Validate);
//! - bytes 1-3: with the selector, the 32-bit seed of the split points and
//!   read lengths (so the same three bytes give other splits under another
//!   selector);
//! - byte 4, `rep`, and byte 5, `split`: when `rep >= 0xe0`, the input is
//!   `data[..at]` then `data[at..]` repeated `1 << ((rep & 0x1f) % 21)`
//!   times, where `at = split * data.len() / 256`, capped near 1.25 MiB; any
//!   smaller `rep` reads the data as it is. This takes small inputs past
//!   the engine's 64 KiB feed and sniff limits and its 1 MiB read buffer,
//!   which mutation alone reaches slowly (a 256-byte tail needs 4096 copies
//!   for 1 MiB, so the exponent goes past 12). Only one `rep` in eight
//!   amplifies: a large input runs about 10 times slower. An amplified
//!   input repeats covered bytes, so its checksum no longer matches and
//!   Verify never finds it Valid (large Valid Verify inputs are in the
//!   engine's `large_inputs_agree` test);
//! - the data from byte 6.
//!
//! Each run writes its input to a scratch file in the temporary directory
//! and removes it; keep `TMPDIR` on a disk, not a small RAM disk, since a
//! crash (an abort) leaves the file of up to about 1.25 MiB behind.
#[path = "../../crates/fair-bioheaders-tools/tests/differential/mod.rs"]
mod differential;

use differential::{CONTAINERS, MODES, check};
use fair_bioheaders_tools::Engine;
use libfuzzer_sys::fuzz_target;
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::OnceLock;

static ENGINE: OnceLock<Engine> = OnceLock::new();
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// The largest amplified input, about 1.25 MiB: past the 1 MiB read
/// buffer (the engine's tests cover 3 MiB).
const CAP: usize = 5 << 18;

/// `data[..at]`, then `data[at..]` repeated (at most `CAP` bytes of it).
fn amplify(data: &[u8], rep: u8, split: u8) -> Cow<'_, [u8]> {
    if rep < 0xe0 {
        return Cow::Borrowed(data);
    }
    let copies = 1usize << ((rep & 0x1f) % 21);
    let at = usize::from(split) * data.len() / 256;
    let (head, tail) = data.split_at(at);
    if copies == 1 || tail.is_empty() {
        return Cow::Borrowed(data);
    }
    let copies = copies.min(CAP / tail.len()).max(1);
    let mut out = Vec::with_capacity(head.len() + tail.len() * copies);
    out.extend_from_slice(head);
    for _ in 0..copies {
        out.extend_from_slice(tail);
    }
    Cow::Owned(out)
}

fuzz_target!(|input: &[u8]| {
    let [selector, a, b, c, rep, split, data @ ..] = input else {
        return;
    };
    let container = CONTAINERS[usize::from(*selector) % CONTAINERS.len()];
    let mode = MODES[usize::from(*selector) / CONTAINERS.len() % MODES.len()];
    let seed = u64::from(u32::from_le_bytes([*a, *b, *c, *selector]));
    let data = amplify(data, *rep, *split);
    let engine = ENGINE.get_or_init(|| Engine::new().unwrap());
    // One scratch file per process (parallel jobs are separate processes).
    let file = FILE.get_or_init(|| {
        std::env::temp_dir().join(format!("fh-fuzz-verify-paths-{}", std::process::id()))
    });
    let _ = check(engine, mode, container, &data, seed, file);
});
