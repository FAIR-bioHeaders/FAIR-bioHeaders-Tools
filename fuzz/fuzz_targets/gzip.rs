#![no_main]
//! The gzip decoder never panics, and feeding it the input in pieces of any
//! size gives the same decompressed bytes and the same outcome as feeding it
//! whole (Tools#214: bytes inflated before invalid deflate data were dropped
//! when that data arrived in the same call).
use fair_bioheaders_tools::gzip::{Decoder, PushError};
use libfuzzer_sys::fuzz_target;

/// Decompressed bytes compared, at most; a sink stops the decoder past it.
const CAP: usize = 1 << 24;

fn decode(data: &[u8], size: usize) -> (u32, usize, String) {
    let mut decoder = Decoder::new();
    let mut crc = crc32fast::Hasher::new();
    let mut total = 0usize;
    let mut sink = |piece: &[u8]| -> Result<(), ()> {
        let keep = piece.len().min(CAP - total);
        crc.update(&piece[..keep]);
        total += keep;
        if total == CAP { Err(()) } else { Ok(()) }
    };
    let mut outcome = String::from("ok");
    for chunk in data.chunks(size) {
        match decoder.push(chunk, &mut sink) {
            Ok(()) => {}
            Err(PushError::Gzip(g)) => {
                outcome = format!("gzip {:?}", g.code);
                break;
            }
            Err(PushError::Sink(())) => {
                outcome = String::from("cap");
                break;
            }
        }
    }
    if outcome == "ok" {
        if let Err(g) = decoder.finish() {
            outcome = format!("gzip {:?}", g.code);
        }
    }
    (crc.finalize(), total, outcome)
}

fuzz_target!(|input: &[u8]| {
    // Two selector bytes, then the gzip input: chunk sizes 1-256 when the
    // high byte is 0, else up to about 128 KiB (past the 64 KiB output
    // buffer and the engine's feed size).
    let [lo, hi, data @ ..] = input else {
        return;
    };
    let size = if *hi == 0 {
        usize::from(*lo) + 1
    } else {
        (usize::from(*hi) << 9) | usize::from(*lo)
    };
    let whole = decode(data, data.len().max(1));
    let chunked = decode(data, size);
    assert_eq!(whole, chunked, "chunk size {size}");
});
