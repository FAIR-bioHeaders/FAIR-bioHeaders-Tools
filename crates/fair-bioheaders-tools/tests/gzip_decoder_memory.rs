// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The gzip decoder's memory (Tools#310). zlib-rs's inflater constructor
//! asserts that its one allocation succeeds, so `gzip::Decoder::try_new`
//! reserves a block of exactly that allocation's layout first (in Wasm),
//! and the Wasm module's allocator keeps that block for it. The layout is
//! pinned here for x86_64 and aarch64 (it differs by target; the Wasm
//! hosts' tests check wasm32's, the one the reservation uses, with
//! `fh_test_inflater`). An allocator that refuses the decoder's 64 KiB
//! output buffer on the test's thread then checks that every whole-input
//! and stream entry point reports running out of memory as its
//! `OutOfMemory` error (`FH_E_RANGE`, `MemoryError`), never a verdict, an
//! internal error or an abort; and that with the buffer allowed the results
//! are unchanged.

use fair_bioheaders_tools::gzip::{self, Decoder};
use fair_bioheaders_tools::{
    CombineError, Container, Engine, EngineError, GenomeInput, HeaderReport, HeaderReportError,
    Operation, ParentInput, ParentLinkError, ParentLinkOptions, StripBytesError, VerifyError,
    VitalStatsError, seqcol::SeqColError,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Write;
use std::path::Path;

struct Refusing;

thread_local! {
    /// Refuse the n-th `alloc` (not `alloc_zeroed`) of 64 KiB at alignment
    /// 1 from now (0: none): the decoder's output buffer.
    static REFUSE_OUTPUT: Cell<usize> = const { Cell::new(0) };
    /// Record the layouts of 64-byte-aligned allocations.
    static RECORD: Cell<bool> = const { Cell::new(false) };
    static ALIGNED: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let refuse = REFUSE_OUTPUT
            .try_with(|r| {
                let n = r.get();
                if n == 0 || layout.size() != 64 << 10 || layout.align() != 1 {
                    return false;
                }
                r.set(n - 1);
                n == 1
            })
            .unwrap_or(false);
        if refuse {
            return std::ptr::null_mut();
        }
        let _ = RECORD.try_with(|r| {
            if r.get() && layout.align() == gzip::INFLATER_ALIGN {
                let _ = ALIGNED.try_with(|a| {
                    let (count, _) = a.get();
                    a.set((count + 1, layout.size()));
                });
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Refusing = Refusing;

/// `f` with the decoder's output buffer refused: the first 64 KiB
/// request, or the `nth` (the whole-input SeqCol's `strip_reader` takes its
/// 64 KiB read buffer first).
fn refusing_nth<T>(nth: usize, f: impl FnOnce() -> T) -> T {
    REFUSE_OUTPUT.with(|r| r.set(nth));
    let out = f();
    REFUSE_OUTPUT.with(|r| r.set(0));
    out
}

fn refusing<T>(f: impl FnOnce() -> T) -> T {
    refusing_nth(1, f)
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn example() -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/example.fhr.fasta"))
        .unwrap()
}

fn is_decoder_memory(message: &str) {
    assert!(
        message
            .starts_with("memory ran out making the gzip decoder (its output buffer, 65536 bytes)"),
        "{message}"
    );
}

#[test]
fn the_inflater_asks_for_the_layout_the_engine_reserves() {
    // One allocation at INFLATER_ALIGN, and no other 64-byte-aligned one:
    // what `try_new` reserves first in Wasm and the module's allocator
    // keeps for it. Its size depends on the target (zlib-rs's `State`; see
    // `gzip::INFLATER_BYTES`), so it is pinned where it was measured,
    // x86_64 and aarch64 (Linux and macOS): a zlib-rs update that changes
    // it fails here, and on wasm32 `fh_test_inflater` in the Wasm hosts.
    ALIGNED.with(|a| a.set((0, 0)));
    RECORD.with(|r| r.set(true));
    let inflate = flate2::Decompress::new(false);
    RECORD.with(|r| r.set(false));
    let (count, bytes) = ALIGNED.with(Cell::get);
    drop(inflate);
    assert_eq!(count, 1, "64-byte-aligned allocations: {count}");
    assert_eq!(bytes % gzip::INFLATER_ALIGN, 0, "{bytes}");
    if cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) {
        assert_eq!(bytes, gzip::INFLATER_BYTES);
    }
    assert_eq!(gzip::INFLATER_BYTES % gzip::INFLATER_ALIGN, 0);
}

#[test]
fn try_new_reports_its_output_buffer() {
    let error = refusing(|| Decoder::try_new().err()).expect("the buffer was refused");
    assert_eq!(error.bytes, 64 << 10);
    is_decoder_memory(&error.to_string());
    // Allowed, it decodes as `new` does.
    let data = example();
    let mut decoder = Decoder::try_new().unwrap();
    let mut out = Vec::new();
    decoder
        .push::<()>(&gzip(&data), &mut |piece| {
            out.extend_from_slice(piece);
            Ok(())
        })
        .unwrap();
    decoder.finish().unwrap();
    assert_eq!(out, data);
}

#[test]
fn every_entry_point_reports_running_out_as_out_of_memory() {
    let engine = Engine::new().unwrap();
    let plain = example();
    let gz = gzip(&plain);

    // The whole-input strip.
    match refusing(|| engine.try_strip_bytes(Container::Fasta, &gz)) {
        Err(StripBytesError::OutOfMemory(m)) => is_decoder_memory(&m),
        other => panic!("strip: {other:?}"),
    }
    // A chunked strip: the stripper reports it, then is finished.
    let mut stripper = engine.stripper(Container::Fasta).unwrap();
    let mut out = Vec::new();
    assert!(refusing(|| stripper.feed(&gz, &mut out)).is_err());
    assert!(stripper.out_of_memory());
    // SeqCol, whole (through `strip_reader`).
    match refusing_nth(2, || engine.seqcol_bytes(&gz)) {
        Err(SeqColError::OutOfMemory(m)) => is_decoder_memory(&m),
        other => panic!("seqcol: {other:?}"),
    }
    // vitalStats, whole and chunked.
    match refusing(|| engine.vital_stats_bytes(&gz)) {
        Err(VitalStatsError::OutOfMemory(m)) => is_decoder_memory(&m),
        other => panic!("vitalStats: {other:?}"),
    }
    // A bounded read (the Wasm whole-input verify and every Wasm verify
    // stream), and an unbounded one (a call failure the bindings map).
    for op in [Operation::Verify, Operation::Validate] {
        match refusing(|| engine.try_verify_bytes(op, Container::Auto, &gz)) {
            Err(VerifyError::OutOfMemory(m)) => is_decoder_memory(&m),
            other => panic!("{op:?}: {other:?}"),
        }
        let error = refusing(|| engine.verify_bytes(op, Container::Auto, &gz)).unwrap_err();
        let message = gzip::decoder_memory(&error).expect("the decoder's memory");
        is_decoder_memory(&message);
        // Typed (review of #329), its message the internal error's it was
        // carried as before.
        assert!(matches!(error, EngineError::DecoderMemory(_)), "{error:?}");
        assert_eq!(
            error.to_string(),
            "internal error: memory ran out making the gzip decoder (its output buffer, 65536 \
             bytes)"
        );
    }
    // A convert (a bounded read).
    match refusing(|| engine.try_convert_bytes(&gz, Container::Fasta, Container::MetadataYaml)) {
        Err(CombineError::OutOfMemory(m)) => is_decoder_memory(&m),
        other => panic!("convert: {other:?}"),
    }
    // Combine: a gzip sequence, and a gzip FASTA read for its metadata.
    match refusing(|| engine.combine_bytes(&plain, Container::Fasta, &gz, Container::Fasta)) {
        Err(CombineError::OutOfMemory(m)) => is_decoder_memory(&m),
        other => panic!("combine: {other:?}"),
    }
    match refusing(|| engine.combine_bytes(&gz, Container::Fasta, &plain, Container::Fasta)) {
        Err(CombineError::OutOfMemory(m)) => is_decoder_memory(&m),
        other => panic!("combine (gzip metadata): {other:?}"),
    }
    // Parent links: a gzip parent and a gzip target.
    let parents = [ParentInput {
        label: "p",
        container: Container::Auto,
        bytes: &gz,
    }];
    let opts = ParentLinkOptions::default();
    for (target, parents) in [(&plain[..], &parents[..]), (&gz[..], &[][..])] {
        match refusing(|| engine.try_verify_parent_links(target, parents, &opts)) {
            Err(ParentLinkError::OutOfMemory(m)) => is_decoder_memory(&m),
            other => panic!("parent links: {other:?}"),
        }
        // The non-try entry (the C ABI's and PyO3's) keeps it typed, so
        // they report it as `FH_E_RANGE` and `MemoryError`, with the
        // message every other caller gives it (review of #329).
        match refusing(|| engine.verify_parent_links(target, parents, &opts)) {
            Err(error @ EngineError::DecoderMemory(_)) => {
                is_decoder_memory(&gzip::decoder_memory(&error).unwrap())
            }
            other => panic!("parent links (non-try): {other:?}"),
        }
    }

    // With the buffer allowed, the same calls give their results.
    let (payload, _) = engine.try_strip_bytes(Container::Fasta, &gz).unwrap();
    assert_eq!(
        payload,
        engine.try_strip_bytes(Container::Fasta, &plain).unwrap().0
    );
    assert_eq!(
        engine.seqcol_bytes(&gz).unwrap(),
        engine.seqcol_bytes(&plain).unwrap()
    );
    assert!(engine.vital_stats_bytes(&gz).is_ok());
    assert!(
        engine
            .try_verify_bytes(Operation::Verify, Container::Auto, &gz)
            .is_ok()
    );
    assert!(
        engine
            .combine_bytes(&plain, Container::Fasta, &gz, Container::Fasta)
            .is_ok()
    );
    assert!(
        engine
            .try_verify_parent_links(&plain, &parents, &opts)
            .is_ok()
    );
}

fn fhgff3_example(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/fhgff3")
            .join(name),
    )
    .unwrap()
}

/// How many of `call`'s gzip decoders are refused before it succeeds: each
/// refusal of the n-th decoder's buffer is a `DecoderMemory` call failure
/// (`FH_E_RANGE`, `MemoryError` in the bindings), never a verdict.
fn decoders_refused(call: impl Fn() -> Result<HeaderReport, HeaderReportError>) -> usize {
    let mut nth = 1;
    loop {
        match refusing_nth(nth, &call) {
            Err(HeaderReportError::Engine(error)) => {
                is_decoder_memory(&gzip::decoder_memory(&error).expect("the decoder's memory"));
                nth += 1;
            }
            // The report, or what the reference raises, as with memory.
            done => {
                assert_eq!(format!("{done:?}"), format!("{:?}", call()));
                return nth - 1;
            }
        }
    }
}

#[test]
fn the_header_report_reports_each_gzip_decoder_running_out() {
    // Review of #329: the FHGFF3 header report of a gzip target trapped on
    // main in Wasm (it reserves no working room). Its gzip decoders: the
    // target's read, then, when the target's header is not well placed, the
    // check for a later gzip fault (`gzip_fault`); and a genome's read,
    // then for a genome whose framing fails the same check over it
    // (`source_gzip_fault`).
    let engine = Engine::new().unwrap();
    let annotation = fhgff3_example("annotation.fhgff3.gff3");
    let genome = fhgff3_example("genome.fhr.fasta");

    // A gzip target that reads: one decoder.
    let target = gzip(&annotation);
    let report = || engine.gff3_header_report("a.gff3.gz", &target, None);
    assert_eq!(decoders_refused(report), 1);

    // A gzip target whose header is not well placed: its read, then
    // `gzip_fault`.
    let misplaced = gzip(&[&annotation[..], b"#~funding: added after the features\n"].concat());
    let report = || engine.gff3_header_report("a.gff3.gz", &misplaced, None);
    assert_eq!(decoders_refused(report), 2);
    assert_eq!(report().unwrap().placement.ok, Some(false));

    // A plain target and a gzip genome whose framing fails: the genome's
    // read, then `source_gzip_fault`.
    let bad_genome = gzip(&[&genome[..], b";~funding: added after the sequence data\n"].concat());
    let report = || {
        engine.gff3_header_report(
            "a.gff3",
            &annotation,
            Some(GenomeInput {
                label: "genome.fhr.fasta.gz",
                container: Some(Container::Fasta),
                bytes: &bad_genome,
            }),
        )
    };
    assert_eq!(decoders_refused(report), 2);
}
