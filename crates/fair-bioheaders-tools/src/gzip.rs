// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Strict gzip and BGZF input (FORMAT.md R1): RFC 1952 members decoded one by
//! one over raw DEFLATE, with header CRC (FHCRC), CRC-32 and ISIZE checks.
//! After the final member only NUL padding may follow; any other byte must
//! start a valid member, otherwise the input is invalid. This keeps the
//! outcomes of the Python reference (`_GzipStream`, `bioheaders/cli.py`).

use crate::diagnostics::Code;
use crate::room_mark::TryGrow;
use flate2::{Decompress, FlushDecompress, Status};

/// The gzip magic bytes.
pub const MAGIC: [u8; 2] = [0x1f, 0x8b];

const FHCRC: u8 = 2;
const FEXTRA: u8 = 4;
const FNAME: u8 = 8;
const FCOMMENT: u8 = 16;

/// A gzip failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GzipError {
    /// Registry code.
    pub code: Code,
    /// Message.
    pub message: String,
}

fn error(code: Code, message: &str) -> GzipError {
    GzipError {
        code,
        message: format!("Invalid gzip input: {message}"),
    }
}

enum State {
    /// Reading a member header.
    Header(Box<Header>),
    /// Inflating member data.
    Data,
    /// Collecting the 8-byte trailer.
    Trailer(Vec<u8>),
    /// A member ended; the next byte decides member or padding.
    Between,
    /// Only NUL bytes may follow.
    Padding,
}

/// The push decoder.
pub struct Decoder {
    state: State,
    inflate: Decompress,
    crc: crc32fast::Hasher,
    size: u32,
    members: u64,
    output: Vec<u8>,
    decompressed: u64,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

/// The inflater's state as zlib-rs 0.6.9 allocates it (`inflate::init`,
/// through flate2's `Decompress::new`): one block holding its state and its
/// 32 KiB window, of exactly this size and [`INFLATER_ALIGN`]. zlib-rs's
/// constructor asserts that this allocation succeeds (it has no fallible
/// constructor), so where memory only grows (Wasm) [`Decoder::try_new`]
/// first reserves a block of this exact layout and frees it, then
/// constructs (Tools#310).
///
/// The size is zlib-rs's `InflateAllocOffsets::new`: its `State` rounded up
/// to 64 bytes, then the window and its 64-byte pad, plus 63 bytes of
/// alignment slack, rounded up to 64. `State` depends on the target: its
/// pointer-sized fields, and its `Crc32Fold`, which only on x86_64 holds a
/// PCLMULQDQ accumulator (four 128-bit registers). So it is 47,360 bytes on
/// wasm32 (the value the module's allocator hands over, proved by the
/// fault-injection build's `fh_test_inflater` in Node and Chicory), 47,552
/// on x86_64 and 47,488 on aarch64 (pinned natively by
/// `tests/gzip_decoder_memory.rs`, which fails if a zlib-rs update changes
/// them). Elsewhere natively the value is unmeasured and unused: the
/// reservation is made only in Wasm.
pub const INFLATER_BYTES: usize = if cfg!(target_arch = "wasm32") {
    47_360
} else if cfg!(target_arch = "x86_64") {
    47_552
} else {
    47_488
};

/// The alignment of the inflater's block ([`INFLATER_BYTES`]).
pub const INFLATER_ALIGN: usize = 64;

/// One [`INFLATER_ALIGN`]-aligned unit of the inflater's block, so that a
/// `Vec` of them has its exact layout without unsafe code.
#[repr(C, align(64))]
struct InflaterUnit([u8; INFLATER_ALIGN]);

const _: () = assert!(std::mem::align_of::<InflaterUnit>() == INFLATER_ALIGN);
const _: () = assert!(INFLATER_BYTES % INFLATER_ALIGN == 0);

/// The decoder's output buffer.
const OUTPUT_BYTES: usize = 64 * 1024;

/// [`Decoder::try_new`] could not have its memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecoderMemory {
    /// What could not be allocated.
    pub what: &'static str,
    /// Its size in bytes.
    pub bytes: usize,
}

impl std::fmt::Display for DecoderMemory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{DECODER_MEMORY} ({}, {} bytes)", self.what, self.bytes)
    }
}

impl std::error::Error for DecoderMemory {}

impl DecoderMemory {
    /// The message of the caller's `OutOfMemory` error.
    pub fn out_of_memory_message(&self) -> String {
        format!("{self}; use a host with more memory")
    }
}

/// The start of [`DecoderMemory`]'s message.
const DECODER_MEMORY: &str = "memory ran out making the gzip decoder";

/// When `error` is [`crate::EngineError::DecoderMemory`] (how a pump or a
/// read reports [`DecoderMemory`]), the message for the caller's
/// `OutOfMemory` error: running out of memory is the host's condition,
/// never a verdict (Tools#310). The C ABI and the Wasm module report it as
/// `FH_E_RANGE`, Python as `MemoryError`.
pub fn decoder_memory(error: &crate::EngineError) -> Option<String> {
    match error {
        crate::EngineError::DecoderMemory(m) => Some(m.out_of_memory_message()),
        _ => None,
    }
}

impl Decoder {
    /// A decoder positioned at the first member header. Its memory is
    /// allocated infallibly; see [`Decoder::try_new`].
    pub fn new() -> Decoder {
        match Self::try_new() {
            Ok(decoder) => decoder,
            Err(e) => panic!("{e}"),
        }
    }

    /// [`Decoder::new`], with its large allocations fallible: the 64 KiB
    /// output buffer is reserved fallibly, and where memory only grows
    /// (Wasm; `combine::room::RESERVED`) a block of the inflater's exact
    /// layout ([`INFLATER_BYTES`], [`INFLATER_ALIGN`]) is reserved and freed
    /// just before the inflater is made, with no allocation in between
    /// (Tools#310). The inflater's own allocation cannot report failure
    /// (zlib-rs asserts it), so this reservation decides: in the Wasm module
    /// the allocator keeps that freed block for the inflater's request,
    /// which then cannot fail; elsewhere it is a probe. What is left are
    /// the decoder's small allocations (the boxed member header, under
    /// 200 bytes).
    pub fn try_new() -> Result<Decoder, DecoderMemory> {
        // In `new`'s order (the member header, the inflater, the output
        // buffer), so the heap the decoder leaves when dropped is the one
        // it always left.
        let state = State::Header(Box::default());
        if crate::combine::room::RESERVED {
            let mut block = Vec::<InflaterUnit>::new();
            block
                .try_grow_exact(INFLATER_BYTES / INFLATER_ALIGN)
                .map_err(|_| DecoderMemory {
                    what: "the inflater's state and window",
                    bytes: INFLATER_BYTES,
                })?;
            drop(block);
        }
        // Nothing may be allocated between the block's release and this.
        let inflate = Decompress::new(false);
        let mut output = Vec::new();
        output
            .try_grow_exact(OUTPUT_BYTES)
            .map_err(|_| DecoderMemory {
                what: "its output buffer",
                bytes: OUTPUT_BYTES,
            })?;
        output.resize(OUTPUT_BYTES, 0);
        if !crate::strip::small_room() {
            return Err(DecoderMemory {
                what: "room beside its output buffer",
                bytes: crate::strip::SMALL_ROOM,
            });
        }
        Ok(Decoder {
            state,
            inflate,
            crc: crc32fast::Hasher::new(),
            size: 0,
            members: 0,
            output,
            decompressed: 0,
        })
    }

    /// Decompressed bytes produced so far.
    pub fn decompressed(&self) -> u64 {
        self.decompressed
    }

    /// Feed compressed bytes; decompressed bytes go to `out` in bounded pieces.
    /// `out` may stop the decoder by returning an error value of its own.
    pub fn push<E>(
        &mut self,
        mut input: &[u8],
        out: &mut dyn FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), PushError<E>> {
        // A call that fills the output buffer may hold more output back
        // with no input left; it is drained before returning, so how the
        // input was split never decides which bytes the sink has seen.
        let mut drain = false;
        while !input.is_empty() || drain {
            drain = false;
            match &mut self.state {
                State::Header(header) => {
                    // Only the header's own bytes are taken; its name and
                    // comment are skipped, never held, whatever their length.
                    let (used, done) = header.feed(input).map_err(PushError::Gzip)?;
                    input = &input[used..];
                    if done {
                        self.inflate.reset(false);
                        self.crc = crc32fast::Hasher::new();
                        self.size = 0;
                        self.state = State::Data;
                    }
                }
                State::Data => {
                    let before_in = self.inflate.total_in();
                    let before_out = self.inflate.total_out();
                    let status =
                        self.inflate
                            .decompress(input, &mut self.output, FlushDecompress::None);
                    let consumed = (self.inflate.total_in() - before_in) as usize;
                    let produced = (self.inflate.total_out() - before_out) as usize;
                    input = &input[consumed..];
                    // Bytes inflated before invalid deflate data go out
                    // first, even from the call that fails: how the
                    // compressed input is split into calls must not decide
                    // whether the sink sees them, so an error the sink finds
                    // in them (a late header line) wins, as it does when the
                    // input arrives in smaller pieces (Tools#214).
                    if produced > 0 {
                        let piece = &self.output[..produced];
                        self.crc.update(piece);
                        self.size = self.size.wrapping_add(produced as u32);
                        self.decompressed += produced as u64;
                        out(piece).map_err(PushError::Sink)?;
                    }
                    let status = status.map_err(|e| {
                        PushError::Gzip(error(
                            Code::R1GzipData,
                            &format!("invalid deflate data ({e})"),
                        ))
                    })?;
                    if status == Status::StreamEnd {
                        self.state = State::Trailer(Vec::with_capacity(8));
                    } else if produced == self.output.len() {
                        drain = true;
                    } else if consumed == 0 && produced == 0 {
                        // Needs more input than this call holds.
                        if input.is_empty() {
                            break;
                        }
                        return Err(PushError::Gzip(error(
                            Code::R1GzipData,
                            "invalid deflate data (no progress)",
                        )));
                    }
                }
                State::Trailer(buffer) => {
                    let take = (8 - buffer.len()).min(input.len());
                    buffer.extend_from_slice(&input[..take]);
                    input = &input[take..];
                    if buffer.len() == 8 {
                        let crc = u32::from_le_bytes(buffer[0..4].try_into().unwrap());
                        let size = u32::from_le_bytes(buffer[4..8].try_into().unwrap());
                        let computed =
                            std::mem::replace(&mut self.crc, crc32fast::Hasher::new()).finalize();
                        if crc != computed {
                            return Err(PushError::Gzip(error(Code::R1GzipCrc, "CRC-32 mismatch")));
                        }
                        if size != self.size {
                            return Err(PushError::Gzip(error(
                                Code::R1GzipLength,
                                "length (ISIZE) mismatch",
                            )));
                        }
                        self.members += 1;
                        self.state = State::Between;
                    }
                }
                State::Between => {
                    if input[0] == 0 {
                        self.state = State::Padding;
                    } else {
                        // A new member, or garbage: zlib decides once it has
                        // two bytes (one alone is a truncated member).
                        self.state = State::Header(Box::default());
                    }
                }
                State::Padding => {
                    if input.iter().any(|b| *b != 0) {
                        return Err(PushError::Gzip(error(
                            Code::R1GzipTrailing,
                            "non-gzip data after final member",
                        )));
                    }
                    input = &[];
                }
            }
        }
        Ok(())
    }

    /// End of compressed input.
    pub fn finish(&mut self) -> Result<(), GzipError> {
        match &self.state {
            State::Between | State::Padding => Ok(()),
            State::Header(header) if header.fixed.len() >= 2 && header.fixed[..2] != MAGIC => {
                Err(error(
                    Code::R1GzipTrailing,
                    "incorrect header check (not a gzip member)",
                ))
            }
            _ => Err(error(Code::R1GzipTruncated, "truncated gzip member")),
        }
    }
}

/// An error from the decoder or from the sink it feeds.
#[derive(Debug)]
pub enum PushError<E> {
    /// The compressed input is invalid.
    Gzip(GzipError),
    /// The sink stopped decoding.
    Sink(E),
}

/// Where a member header is being read.
#[derive(Default)]
enum HeaderStage {
    /// The 10 fixed bytes.
    #[default]
    Fixed,
    /// The 2-byte FEXTRA length.
    ExtraLength,
    /// FEXTRA data bytes still to skip.
    Extra(usize),
    /// The FNAME field, up to its NUL.
    Name,
    /// The FCOMMENT field, up to its NUL.
    Comment,
    /// The 2-byte FHCRC.
    Crc,
}

/// A member header read as it arrives (RFC 1952), checked as zlib checks
/// it. Variable fields are skipped without being held, so any length is
/// accepted, as zlib (and the reference) accept it, and memory stays
/// bounded; FHCRC is checked against a running CRC of the header bytes.
#[derive(Default)]
struct Header {
    fixed: Vec<u8>,
    stage: HeaderStage,
    /// FEXTRA length or FHCRC bytes collected so far.
    pair: Vec<u8>,
    crc: crc32fast::Hasher,
}

impl Header {
    fn flags(&self) -> u8 {
        self.fixed[3]
    }

    /// The stage after `stage`, skipping fields the flags leave out; `None`
    /// once the header is complete.
    fn next(&self, stage: &HeaderStage) -> Option<HeaderStage> {
        let flags = self.flags();
        let order = [
            (FEXTRA, HeaderStage::ExtraLength),
            (FNAME, HeaderStage::Name),
            (FCOMMENT, HeaderStage::Comment),
            (FHCRC, HeaderStage::Crc),
        ];
        let after = match stage {
            HeaderStage::Fixed => 0,
            HeaderStage::ExtraLength | HeaderStage::Extra(_) => 1,
            HeaderStage::Name => 2,
            HeaderStage::Comment => 3,
            HeaderStage::Crc => 4,
        };
        order
            .into_iter()
            .skip(after)
            .find(|(flag, _)| flags & flag != 0)
            .map(|(_, stage)| stage)
    }

    /// Read header bytes from `input`: how many it used, and whether the
    /// header is complete.
    fn feed(&mut self, input: &[u8]) -> Result<(usize, bool), GzipError> {
        let mut used = 0;
        while used < input.len() {
            let rest = &input[used..];
            let (taken, finished) = match &mut self.stage {
                HeaderStage::Fixed => {
                    // zlib reads the magic, then the method and flags, two
                    // bytes at a time: a shorter header is a truncated member.
                    let take = (10 - self.fixed.len()).min(rest.len());
                    self.fixed.extend_from_slice(&rest[..take]);
                    if self.fixed.len() >= 2 && self.fixed[..2] != MAGIC {
                        return Err(error(
                            Code::R1GzipTrailing,
                            "incorrect header check (not a gzip member)",
                        ));
                    }
                    if self.fixed.len() >= 4 && self.fixed[2] != 8 {
                        return Err(error(Code::R1GzipHeader, "unknown compression method"));
                    }
                    if self.fixed.len() >= 4 && self.fixed[3] & 0xe0 != 0 {
                        return Err(error(Code::R1GzipHeader, "unknown header flags set"));
                    }
                    (take, self.fixed.len() == 10)
                }
                HeaderStage::ExtraLength => {
                    let take = (2 - self.pair.len()).min(rest.len());
                    self.pair.extend_from_slice(&rest[..take]);
                    (take, self.pair.len() == 2)
                }
                HeaderStage::Extra(left) => {
                    let take = (*left).min(rest.len());
                    *left -= take;
                    (take, *left == 0)
                }
                HeaderStage::Name | HeaderStage::Comment => {
                    match rest.iter().position(|b| *b == 0) {
                        Some(end) => (end + 1, true),
                        None => (rest.len(), false),
                    }
                }
                HeaderStage::Crc => {
                    let take = (2 - self.pair.len()).min(rest.len());
                    self.pair.extend_from_slice(&rest[..take]);
                    used += take;
                    if self.pair.len() < 2 {
                        continue;
                    }
                    let stated = u16::from_le_bytes([self.pair[0], self.pair[1]]);
                    let computed = (self.crc.clone().finalize() & 0xffff) as u16;
                    if stated != computed {
                        return Err(error(Code::R1GzipHeaderCrc, "header crc mismatch"));
                    }
                    return Ok((used, true));
                }
            };
            self.crc.update(&rest[..taken]);
            used += taken;
            if !finished {
                continue;
            }
            let stage = std::mem::take(&mut self.stage);
            let next = match stage {
                HeaderStage::ExtraLength => {
                    let length = usize::from(u16::from_le_bytes([self.pair[0], self.pair[1]]));
                    self.pair.clear();
                    if length > 0 {
                        Some(HeaderStage::Extra(length))
                    } else {
                        self.next(&HeaderStage::Extra(0))
                    }
                }
                other => self.next(&other),
            };
            match next {
                Some(stage) => self.stage = stage,
                None => return Ok((used, true)),
            }
        }
        Ok((used, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn decode(input: &[u8], chunk: usize) -> Result<Vec<u8>, GzipError> {
        let mut decoder = Decoder::new();
        let mut output = Vec::new();
        for piece in input.chunks(chunk) {
            decoder
                .push::<()>(piece, &mut |d| {
                    output.extend_from_slice(d);
                    Ok(())
                })
                .map_err(|e| match e {
                    PushError::Gzip(g) => g,
                    PushError::Sink(()) => unreachable!(),
                })?;
        }
        decoder.finish()?;
        Ok(output)
    }

    #[test]
    fn members_padding_and_trailing_data() {
        let mut two = gzip(b"hello ");
        two.extend(gzip(b"world"));
        for size in [1, 3, 7, 1000] {
            assert_eq!(decode(&two, size).unwrap(), b"hello world");
            let mut padded = two.clone();
            padded.extend([0u8; 9]);
            assert_eq!(decode(&padded, size).unwrap(), b"hello world");
            let mut trailing = two.clone();
            trailing.extend(b"junk");
            assert_eq!(
                decode(&trailing, size).unwrap_err().code,
                Code::R1GzipTrailing
            );
            let truncated = &two[..two.len() - 3];
            assert_eq!(
                decode(truncated, size).unwrap_err().code,
                Code::R1GzipTruncated
            );
        }
    }

    /// A gzip member: a stored block holding `data`, then a block of the
    /// reserved type 3, which is invalid deflate data.
    fn stored_then_invalid(data: &[u8]) -> Vec<u8> {
        let mut member = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        let length = u16::try_from(data.len()).unwrap();
        member.push(0); // BFINAL 0, BTYPE 00 (stored)
        member.extend(length.to_le_bytes());
        member.extend((!length).to_le_bytes());
        member.extend_from_slice(data);
        member.push(0b111); // BFINAL 1, BTYPE 11 (reserved)
        member
    }

    /// What the fix below relies on (review of #289): when a flate2 (zlib-rs)
    /// call fails on invalid deflate data, `total_out` already counts the
    /// bytes it wrote before the failure, and `total_in` the bytes it read.
    /// A flate2 or zlib-rs update that changes this must fail here.
    #[test]
    fn flate2_counts_output_written_before_an_error() {
        let data = b">a\nAC\n;~x: 1\n";
        let member = stored_then_invalid(data);
        let raw = &member[10..];
        let mut inflate = Decompress::new(false);
        let mut output = vec![0u8; 1024];
        let status = inflate.decompress(raw, &mut output, FlushDecompress::None);
        assert!(status.is_err());
        assert_eq!(inflate.total_out(), data.len() as u64);
        assert_eq!(&output[..data.len()], data);
        assert!(inflate.total_in() > data.len() as u64);
    }

    /// Tools#214 (fuzz, seqcol): the bytes inflated before invalid deflate
    /// data reach the sink, then the error, however the input is split. The
    /// call that met the error used to drop its output, so a sink error in
    /// it (a late header line) surfaced only when the input came in pieces.
    #[test]
    fn output_before_invalid_deflate_is_kept_for_every_split() {
        let data = b">a\nAC\n;~x: 1\n";
        let member = stored_then_invalid(data);
        for size in 1..=member.len() {
            let mut decoder = Decoder::new();
            let mut output = Vec::new();
            let mut failure = None;
            for piece in member.chunks(size) {
                let pushed = decoder.push::<()>(piece, &mut |d| {
                    output.extend_from_slice(d);
                    Ok(())
                });
                if let Err(PushError::Gzip(g)) = pushed {
                    failure = Some(g.code);
                    break;
                }
            }
            assert_eq!(output, data, "chunk {size}");
            assert_eq!(failure, Some(Code::R1GzipData), "chunk {size}");
            // A sink that stops on those bytes stops the decoder first.
            let mut decoder = Decoder::new();
            let mut stopped = Ok(());
            for piece in member.chunks(size) {
                stopped = decoder.push(piece, &mut |_| Err("sink"));
                if stopped.is_err() {
                    break;
                }
            }
            assert!(
                matches!(stopped, Err(PushError::Sink("sink"))),
                "chunk {size}"
            );
        }
    }

    /// Tools#214 (fuzz, gzip target): a call that filled the output buffer
    /// with no input left held the rest of its output back until the next
    /// push, so a member cut short lost different bytes for different
    /// splits. The decoder drains it before returning.
    #[test]
    fn full_output_buffer_is_drained_for_every_split() {
        let input = include_bytes!("../tests/corpus/regression-gzip-full-output-drain.bin");
        let run = |size: usize| {
            let mut decoder = Decoder::new();
            let mut output = Vec::new();
            let mut failure = None;
            for piece in input.chunks(size) {
                let pushed = decoder.push::<()>(piece, &mut |d| {
                    output.extend_from_slice(d);
                    Ok(())
                });
                if let Err(PushError::Gzip(g)) = pushed {
                    failure = Some(g.code);
                    break;
                }
            }
            if failure.is_none() {
                failure = decoder.finish().err().map(|g| g.code);
            }
            (output, failure)
        };
        let whole = run(input.len());
        assert_eq!(whole.1, Some(Code::R1GzipTruncated));
        for size in 1..=64 {
            assert!(run(size) == whole, "chunk {size}");
        }
    }

    /// A member with optional header fields; `hcrc` appends a header CRC,
    /// correct or (with `bad`) not.
    fn member_with(
        data: &[u8],
        extra: Option<&[u8]>,
        name: Option<&[u8]>,
        comment: Option<&[u8]>,
        hcrc: Option<bool>,
    ) -> Vec<u8> {
        let mut flags = 0;
        for (flag, on) in [
            (FEXTRA, extra.is_some()),
            (FNAME, name.is_some()),
            (FCOMMENT, comment.is_some()),
            (FHCRC, hcrc.is_some()),
        ] {
            if on {
                flags |= flag;
            }
        }
        let mut member = vec![0x1f, 0x8b, 8, flags, 0, 0, 0, 0, 0, 0xff];
        if let Some(extra) = extra {
            member.extend(u16::try_from(extra.len()).unwrap().to_le_bytes());
            member.extend_from_slice(extra);
        }
        for field in [name, comment].into_iter().flatten() {
            member.extend_from_slice(field);
            member.push(0);
        }
        if let Some(good) = hcrc {
            let crc = (crc32fast::hash(&member) & 0xffff) as u16 ^ u16::from(!good);
            member.extend(crc.to_le_bytes());
        }
        let body = gzip(data);
        member.extend_from_slice(&body[10..]);
        member
    }

    /// Review of #289 (5c): header fields of any length are accepted, as zlib
    /// and the reference accept them, for every split (a 1 MiB limit used to
    /// apply only while the field's NUL had not arrived), and FHCRC is
    /// checked the same way however the header is split.
    #[test]
    fn header_fields_any_length_every_split() {
        let long = vec![b'n'; 1_500_000];
        let data = b">a\nACGT\n";
        let cases = [
            (member_with(data, None, Some(&long), None, None), None),
            (
                member_with(
                    data,
                    Some(&long[..65_535]),
                    Some(b"x.fa"),
                    Some(&long),
                    Some(true),
                ),
                None,
            ),
            (
                member_with(data, Some(b""), None, Some(b"c"), Some(true)),
                None,
            ),
            (
                member_with(data, Some(b"ab"), Some(b"x"), None, Some(false)),
                Some(Code::R1GzipHeaderCrc),
            ),
        ];
        for (member, failure) in cases {
            for size in [1, 2, 3, 7, 11, 4096, 1 << 16, 1 << 20, member.len()] {
                if size < 4096 && member.len() > 100_000 {
                    continue;
                }
                match decode(&member, size) {
                    Ok(out) => {
                        assert_eq!(failure, None, "chunk {size}");
                        assert_eq!(out, data, "chunk {size}");
                    }
                    Err(e) => assert_eq!(Some(e.code), failure, "chunk {size}"),
                }
            }
        }
    }

    /// Review of #289 (5d): a header takes only its own bytes, so a whole
    /// buffer of many members decodes without copying the rest of the input
    /// once per member.
    #[test]
    fn many_members_in_one_push() {
        let mut input = Vec::new();
        let mut expected = Vec::new();
        for i in 0..2000u32 {
            let piece = format!(">s{i}\nACGT\n");
            input.extend(gzip(piece.as_bytes()));
            expected.extend_from_slice(piece.as_bytes());
        }
        assert_eq!(decode(&input, input.len()).unwrap(), expected);
        assert_eq!(decode(&input, 5).unwrap(), expected);
    }

    #[test]
    fn crc_mismatch() {
        let mut data = gzip(b"hello");
        let n = data.len();
        data[n - 8] ^= 1;
        assert_eq!(decode(&data, 4).unwrap_err().code, Code::R1GzipCrc);
    }
}
