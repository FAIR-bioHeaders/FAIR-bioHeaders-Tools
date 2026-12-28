// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A panic inside the boundary becomes FH_E_INTERNAL and the process
//! continues (Tools#207 section 3). Built only with `fault-injection`.

#![cfg(feature = "fault-injection")]

use fhcore::*;
use std::ptr;

#[test]
fn panic_becomes_internal_and_process_survives() {
    let mut err = ptr::null_mut();
    assert_eq!(unsafe { fh_test_panic(&mut err) }, FH_E_INTERNAL);
    assert_eq!(unsafe { fh_error_code(err) }, FH_E_INTERNAL);
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(text.contains("fault-injection"), "{text}");
    unsafe { fh_error_free(err) };
    // Still usable afterwards.
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    unsafe { fh_engine_free(e) };
}

// The SeqCol allocation hook (`seqcol::fault::fail_allocation_at_record`)
// is process-wide: while it is set, every digester in this test binary fails
// at that record. Any SeqCol test added here must run one at a time with this
// one (a shared lock, or `--test-threads=1`).
/// Serializes the SeqCol tests here, whose hooks are process-wide.
static SEQCOL_HOOKS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn seqcol_out_of_memory_is_range_and_engine_survives() {
    let _hooks = SEQCOL_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    // The collection's allocation fails at the second record, as when
    // memory runs out below the limit: a call failure (FH_E_RANGE), not a
    // verdict about the file, and the engine works afterwards.
    let data = b">a\nACGT\n>b\nACGT\n>c\nACGT\n";
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    fair_bioheaders_tools::seqcol::fault::fail_allocation_at_record(2);
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) };
    fair_bioheaders_tools::seqcol::fault::fail_allocation_at_record(0);
    assert_eq!(rc, FH_E_RANGE);
    assert!(r.is_null());
    assert_eq!(unsafe { fh_error_code(err) }, FH_E_RANGE);
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(
        text.contains("memory ran out computing the sequence collection at record 2"),
        "{text}"
    );
    assert!(text.contains("use a host with more memory"), "{text}");
    // The limit it ran out below is seqcol_memory_bytes (default 2 GiB, ABI 0.7).
    assert!(
        text.contains("below the seqcol_memory_bytes limit of 2147483648 bytes"),
        "{text}"
    );
    unsafe { fh_error_free(err) };
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(
        unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) },
        FH_OK
    );
    assert_eq!(unsafe { fh_seqcol_status(r) }, FH_SEQCOL_COMPUTED);
    assert_eq!(unsafe { fh_seqcol_count(r) }, 3);
    unsafe { fh_seqcol_free(r) };
    unsafe { fh_engine_free(e) };
}

// The combine output hook (`combine::fault::fail_output_allocation`) is
// process-wide too: while it is set, every in-memory combine in this test
// binary fails. Every test here that combines (or sets the hook) holds
// COMBINE_HOOKS.
/// Serializes the tests here that combine, whose hook is process-wide.
static COMBINE_HOOKS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn combine_out_of_memory_is_range_and_engine_survives() {
    let _hooks = COMBINE_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    // The output buffer cannot be allocated, as when memory runs out: a
    // call failure (FH_E_RANGE), not a verdict about the inputs, and the
    // engine works afterwards.
    let meta = b"schema: https://example.org/x.json\nschemaVersion: 1.0\n";
    let seq = b">s\nACGT\n";
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    let combine = |out: &mut *mut fh_written, err: &mut *mut fh_error| unsafe {
        fh_engine_combine_bytes(
            e,
            FH_C_METADATA_YAML,
            meta.as_ptr(),
            meta.len(),
            FH_C_FASTA,
            seq.as_ptr(),
            seq.len(),
            out,
            err,
        )
    };
    fair_bioheaders_tools::combine::fault::fail_output_allocation(true);
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = combine(&mut r, &mut err);
    fair_bioheaders_tools::combine::fault::fail_output_allocation(false);
    assert_eq!(rc, FH_E_RANGE);
    assert!(r.is_null());
    assert_eq!(unsafe { fh_error_code(err) }, FH_E_RANGE);
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(
        text.contains("memory ran out holding the combined output in memory"),
        "{text}"
    );
    assert!(text.contains("use a host with more memory"), "{text}");
    unsafe { fh_error_free(err) };
    // Afterwards the same call gets past the allocation: a verdict (this
    // record is rejected by validation) rather than a call failure.
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(combine(&mut r, &mut err), FH_OK);
    assert!(err.is_null());
    assert!(matches!(
        unsafe { fh_written_status(r) },
        FH_WRITTEN_OK | FH_WRITTEN_REJECTED
    ));
    unsafe { fh_written_free(r) };
    unsafe { fh_engine_free(e) };
    // Here, not in a test of its own: the hook is process-wide.
    combine_rejection_comes_before_the_output_is_reserved();
}

/// Spec 017 T087 (Tools#314): with the output buffer's allocation failing,
/// a sequence rejected at its first bytes (a BOM, a late header line, a
/// GFF3 header before its version line, a header over `header_bytes`) is
/// still that rejection, plain, gzip and BGZF, not FH_E_RANGE: a gzip/BGZF
/// sequence is measured by a dry run of the strip first, and a plain one
/// whose buffer does not fit is measured before the error. Before, the
/// buffer was reserved first (for gzip after inflating the whole input).
fn combine_rejection_comes_before_the_output_is_reserved() {
    // Called with COMBINE_HOOKS held (from the test above).
    use std::io::Write;
    let gzip = |data: &[u8]| {
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(data).unwrap();
        z.finish().unwrap()
    };
    let bgzf = |data: &[u8]| {
        let mut out = Vec::new();
        for piece in data.chunks(65_280).chain(std::iter::once(&[][..])) {
            out.extend_from_slice(&gzip(piece));
        }
        out
    };
    let example = |name: &str| {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples")
                .join(name),
        )
        .unwrap()
    };
    let fasta = example("example.fhr.fasta");
    let gff3 = example("r4-current/fhgff3/annotation.fhgff3.gff3");
    let body = b"ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGT\n".repeat(20_000);
    let limit = format!(";~a: {}\n>s\n", "x".repeat(1_100_000));
    // (metadata, container, the sequence's first bytes, the code).
    type Case<'a> = (&'a [u8], i32, &'a [u8], &'a [u8]);
    let cases: [Case; 5] = [
        (
            &fasta,
            FH_C_FASTA,
            b"\xef\xbb\xbf>s\n",
            b"R7.byte-order-mark",
        ),
        (
            &fasta,
            FH_C_FASTA,
            b">s\nACGT\n;~late: 1\n",
            b"R10.late-header",
        ),
        (
            &gff3,
            FH_C_GFF3,
            b"#~a: 1\n",
            b"G1.header-before-version-line",
        ),
        (&fasta, FH_C_FASTA, limit.as_bytes(), b"LIMIT.header-bytes"),
        (&gff3, FH_C_GFF3, b"chr1\t.\tgene\n", b"G1.bad-version-line"),
    ];
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    for (meta, container, head, code) in cases {
        let plain = [head, &body[..]].concat();
        for (variant, seq) in [
            ("plain", plain.clone()),
            ("gzip", gzip(&plain)),
            ("bgzf", bgzf(&plain)),
        ] {
            let what = format!("{} {variant}", String::from_utf8_lossy(code));
            fair_bioheaders_tools::combine::fault::fail_output_allocation(true);
            let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
            let rc = unsafe {
                fh_engine_combine_bytes(
                    e,
                    container,
                    meta.as_ptr(),
                    meta.len(),
                    container,
                    seq.as_ptr(),
                    seq.len(),
                    &mut r,
                    &mut err,
                )
            };
            fair_bioheaders_tools::combine::fault::fail_output_allocation(false);
            assert_eq!(rc, FH_OK, "{what}");
            assert!(err.is_null(), "{what}");
            assert_eq!(
                unsafe { fh_written_status(r) },
                FH_WRITTEN_REJECTED,
                "{what}"
            );
            let (mut p, mut n) = (ptr::null(), 0);
            assert_eq!(
                unsafe { fh_written_diag_text(r, 0, FH_DIAG_CODE, &mut p, &mut n) },
                FH_OK
            );
            assert_eq!(unsafe { std::slice::from_raw_parts(p, n) }, code, "{what}");
            unsafe { fh_written_free(r) };
        }
    }
    unsafe { fh_engine_free(e) };
}

// The whole-input strip's payload hook (`strip::fault::fail_output_allocation`)
// is process-wide too: while it is set, every `fh_engine_strip_bytes` in
// this test binary fails. No other test here strips.
#[test]
fn strip_bytes_out_of_memory_is_range_and_engine_survives() {
    // Spec 017 T013g: the payload buffer cannot be allocated, as when
    // memory runs out: a call failure (FH_E_RANGE) with no result, not a
    // rejection and not an abort, and the engine works afterwards.
    for data in [&b";~schema: x\n>s\nACGT\n"[..], &[0x1f, 0x8b, 0x08][..]] {
        let mut e = ptr::null_mut();
        assert_eq!(
            unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
            FH_OK
        );
        let strip = |out: &mut *mut fh_strip, err: &mut *mut fh_error| unsafe {
            fh_engine_strip_bytes(e, FH_C_AUTO, data.as_ptr(), data.len(), out, err)
        };
        fair_bioheaders_tools::strip::fault::fail_output_allocation(true);
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        let rc = strip(&mut r, &mut err);
        fair_bioheaders_tools::strip::fault::fail_output_allocation(false);
        assert_eq!(rc, FH_E_RANGE);
        assert!(r.is_null());
        assert_eq!(unsafe { fh_error_code(err) }, FH_E_RANGE);
        let (mut p, mut n) = (ptr::null(), 0);
        unsafe { fh_error_message(err, &mut p, &mut n) };
        let text =
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
        assert!(
            text.contains("memory ran out holding the stripped payload in memory"),
            "{text}"
        );
        assert!(text.contains("use a host with more memory"), "{text}");
        unsafe { fh_error_free(err) };
        // Afterwards the same call gets past the allocation: stripped, or
        // (the truncated gzip stream) a rejection, a verdict.
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        assert_eq!(strip(&mut r, &mut err), FH_OK);
        assert!(err.is_null());
        assert!(matches!(
            unsafe { fh_strip_status(r) },
            FH_STRIP_STRIPPED | FH_STRIP_REJECTED
        ));
        unsafe { fh_strip_free(r) };
        unsafe { fh_engine_free(e) };
    }
}

// The SeqCol result conversion hook (`test_fail_seqcol_conversion`) is
// process-wide too: both SeqCol tests hold `SEQCOL_HOOKS`.
#[test]
fn seqcol_result_conversion_out_of_memory_is_range() {
    let _hooks = SEQCOL_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    // Review of #309 (P3): the C result moves the names and identifiers
    // into NUL-terminated buffers fallibly; memory that runs out there is
    // FH_E_RANGE with no result, not an abort.
    let data = b">a\nACGT\n>b\nACGT\n";
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    fhcore::test_fail_seqcol_conversion(true);
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) };
    fhcore::test_fail_seqcol_conversion(false);
    assert_eq!(rc, FH_E_RANGE);
    assert!(r.is_null());
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(
        text.contains("memory ran out holding the sequence collection's 2 records"),
        "{text}"
    );
    unsafe { fh_error_free(err) };
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(
        unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) },
        FH_OK
    );
    assert_eq!(unsafe { fh_seqcol_count(r) }, 2);
    let (mut p, mut n) = (ptr::null(), 0);
    assert_eq!(unsafe { fh_seqcol_name_at(r, 1, &mut p, &mut n) }, FH_OK);
    assert_eq!(unsafe { std::slice::from_raw_parts(p, n + 1) }, b"b\0");
    unsafe { fh_seqcol_free(r) };
    unsafe { fh_engine_free(e) };
}

// The migrate conversion hook (`test_fail_migrated_conversion`) is
// process-wide: while it is set, every migrate result in this test binary
// fails. Every test here that migrates holds `MIGRATE_HOOK`. Building the FASTA
// input combines, so the next test also holds COMBINE_HOOKS.
static MIGRATE_HOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn migrate_out_of_memory_is_range_with_a_document_and_engine_survives() {
    let _hook = MIGRATE_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    let _hooks = COMBINE_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    // An FHR 2.1 record (raw-main, read by V8 under the default profile),
    // as metadata and as a stamped FASTA (file input).
    let record = format!(
        r#"{{"schema": "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json",
            "schemaVersion": "2.1", "genome": "Synthetic genome",
            "taxon": {{"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}},
            "version": "1.0.0", "metadataAuthor": [{{"name": "A. Person"}}],
            "assemblyAuthor": [{{"name": "A. Person"}}], "dateCreated": "2026-12-20",
            "masking": "not-masked", "checksum": "{}"}}"#,
        "caPY59m/5GoHrL9jOutg0Il2fM0uDvhKgWBB6iWE6aE="
    );
    let fasta = fair_bioheaders_tools::Engine::new()
        .unwrap()
        .combine_bytes(
            record.as_bytes(),
            fair_bioheaders_tools::Container::MetadataJson,
            b">c1\nACGT\n",
            fair_bioheaders_tools::Container::Fasta,
        )
        .unwrap()
        .output;
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    for (container, input, name) in [
        (FH_C_METADATA_JSON, record.as_bytes(), "metadata-json"),
        (FH_C_FASTA, &fasta[..], "fasta"),
    ] {
        let migrate = |out: &mut *mut fh_migrated, err: &mut *mut fh_error| unsafe {
            fh_engine_migrate_bytes(
                e,
                container,
                input.as_ptr(),
                input.len(),
                ptr::null(),
                0,
                out,
                err,
            )
        };
        fhcore::test_fail_migrated_conversion(true);
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        let rc = migrate(&mut r, &mut err);
        fhcore::test_fail_migrated_conversion(false);
        // A call failure (FH_E_RANGE), never an abort, with the M9.2 document.
        assert_eq!(rc, FH_E_RANGE, "{name}");
        assert!(r.is_null());
        assert_eq!(unsafe { fh_error_code(err) }, FH_E_RANGE);
        let (mut p, mut n) = (ptr::null(), 0);
        unsafe { fh_error_message(err, &mut p, &mut n) };
        let text =
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
        let document: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(document["reportVersion"], "1.0");
        assert_eq!(document["status"], "error");
        assert_eq!(document["error"]["kind"], "out-of-memory");
        assert!(
            document["error"]["message"]
                .as_str()
                .unwrap()
                .contains("memory ran out handing the migrated output to the C caller"),
            "{text}"
        );
        // What the call had read stays; what it decided does not.
        assert_eq!(document["container"], name);
        assert_eq!(document["source"]["headerType"], "FHR");
        assert_eq!(document["outputBytes"], 0);
        assert_eq!(document["changes"], serde_json::json!([]));
        unsafe { fh_error_free(err) };
        // The engine works afterwards.
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        assert_eq!(migrate(&mut r, &mut err), FH_OK);
        assert_eq!(unsafe { fh_migrated_status(r) }, FH_MIGRATE_MIGRATED);
        let (mut p, mut n) = (ptr::null(), 0);
        assert_eq!(unsafe { fh_migrated_output(r, &mut p, &mut n) }, FH_OK);
        assert!(n > 0);
        unsafe { fh_migrated_free(r) };
    }
    // The report branch: a check_only result has no output, so the first
    // copy for the C caller is the report.
    let message_of = |err: *mut fh_error| {
        let (mut p, mut n) = (ptr::null(), 0);
        unsafe { fh_error_message(err, &mut p, &mut n) };
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned()
    };
    let check_only = br#"{"check_only": true}"#;
    fhcore::test_fail_migrated_conversion(true);
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_bytes(
            e,
            FH_C_METADATA_JSON,
            record.as_ptr(),
            record.len(),
            check_only.as_ptr(),
            check_only.len(),
            &mut r,
            &mut err,
        )
    };
    fhcore::test_fail_migrated_conversion(false);
    assert_eq!(rc, FH_E_RANGE);
    assert!(r.is_null());
    let text = message_of(err);
    let document: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(document["status"], "error");
    assert_eq!(document["error"]["kind"], "out-of-memory");
    assert!(
        document["error"]["message"]
            .as_str()
            .unwrap()
            .contains("memory ran out handing the migrate report to the C caller"),
        "{text}"
    );
    assert_eq!(document["source"]["headerType"], "FHR");
    unsafe { fh_error_free(err) };
    // The ledger branch: the result exists; the hook fails the ledger copy.
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(
        unsafe {
            fh_engine_migrate_bytes(
                e,
                FH_C_METADATA_JSON,
                record.as_ptr(),
                record.len(),
                ptr::null(),
                0,
                &mut r,
                &mut err,
            )
        },
        FH_OK
    );
    assert_eq!(unsafe { fh_migrated_status(r) }, FH_MIGRATE_MIGRATED);
    fhcore::test_fail_migrated_conversion(true);
    let (mut p, mut n) = (ptr::null(), 0usize);
    let rc = unsafe { fh_migrated_ledger_json(r, ptr::null(), 0, &mut p, &mut n, &mut err) };
    fhcore::test_fail_migrated_conversion(false);
    assert_eq!(rc, FH_E_RANGE);
    assert!(p.is_null());
    assert_eq!(n, 0);
    let text = message_of(err);
    let document: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(document["status"], "error");
    assert_eq!(document["error"]["kind"], "out-of-memory");
    assert!(
        document["error"]["message"]
            .as_str()
            .unwrap()
            .contains("memory ran out handing the ledger to the C caller"),
        "{text}"
    );
    unsafe { fh_error_free(err) };
    // The result still hands its ledger afterwards.
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_migrated_ledger_json(r, ptr::null(), 0, &mut p, &mut n, &mut err) },
        FH_OK
    );
    assert!(n > 0);
    unsafe { fh_migrated_free(r) };
    unsafe { fh_engine_free(e) };
}

/// Every JSON text the C ABI hands out, with its allocation failing (specs/021
/// PR-12, T047): FH_E_RANGE with nothing handed out, or for an error document
/// the error's own code with its message, and the same call works afterwards.
#[test]
fn json_texts_that_do_not_fit_are_range_and_the_call_works_again() {
    let _hook = MIGRATE_HOOK.lock().unwrap_or_else(|e| e.into_inner());
    use fair_bioheaders_tools::binding::document::fault::fail_writes;

    fn message(err: *mut fh_error) -> String {
        let (mut p, mut n) = (ptr::null(), 0);
        unsafe {
            assert_eq!(fh_error_message(err, &mut p, &mut n), FH_OK);
            // The NUL after the text is there.
            assert_eq!(*p.add(n), 0);
            let text = std::slice::from_raw_parts(p, n).to_vec();
            fh_error_free(err);
            String::from_utf8(text).unwrap()
        }
    }
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/example.fhr.fasta"
    );
    let data = std::fs::read(path).unwrap();
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );

    // A report: its applied limits, then its derived view.
    let verify = |r: &mut *mut fh_result, err: &mut *mut fh_error| unsafe {
        fh_verify_bytes(
            e,
            FH_OP_VERIFY,
            FH_C_FASTA,
            data.as_ptr(),
            data.len(),
            r,
            err,
        )
    };
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    fail_writes(1);
    assert_eq!(verify(&mut r, &mut err), FH_E_RANGE);
    assert!(r.is_null());
    let text = message(err);
    assert!(text.contains("does not fit in memory"), "{text}");
    assert_eq!(verify(&mut r, &mut err), FH_OK);
    let (mut p, mut n) = (data.as_ptr(), 7usize);
    fail_writes(1);
    assert_eq!(unsafe { fh_result_json(r, &mut p, &mut n) }, FH_E_RANGE);
    assert!(p.is_null() && n == 0, "nothing is handed out");
    assert_eq!(unsafe { fh_result_json(r, &mut p, &mut n) }, FH_OK);
    let json = unsafe { std::slice::from_raw_parts(p, n) };
    assert!(json.starts_with(br#"{"outcome":"#));
    unsafe { fh_result_free(r) };

    // Parent links: each text of the result in turn, until none is left.
    let mut set = ptr::null_mut();
    assert_eq!(unsafe { fh_parent_set_new(&mut set) }, FH_OK);
    for label in ["a", "b"] {
        let rc = unsafe {
            fh_parent_set_add(
                set,
                label.as_ptr(),
                label.len(),
                FH_C_FASTA,
                data.as_ptr(),
                data.len(),
                ptr::null_mut(),
            )
        };
        assert_eq!(rc, FH_OK);
    }
    let mut failed = 0;
    loop {
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        fail_writes(1 << failed);
        let rc = unsafe {
            fh_engine_verify_parent_links(
                e,
                FH_C_FASTA,
                data.as_ptr(),
                data.len(),
                set,
                0,
                &mut r,
                &mut err,
            )
        };
        fail_writes(0);
        if rc == FH_OK {
            unsafe { fh_parentlinks_free(r) };
            break;
        }
        assert_eq!(rc, FH_E_RANGE, "text {failed}");
        assert!(r.is_null());
        assert!(message(err).contains("does not fit in memory"));
        failed += 1;
    }
    // The view, each parent's metadata and limits, and the target's limits.
    assert_eq!(failed, 6);
    unsafe { fh_parent_set_free(set) };

    // An error document: the error keeps its code and gives its message.
    let migrate = |container, which| {
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        fail_writes(which);
        let rc = unsafe {
            fh_engine_migrate_bytes(
                e,
                container,
                data.as_ptr(),
                data.len(),
                br#"{"check_only":true}"#.as_ptr(),
                19,
                &mut r,
                &mut err,
            )
        };
        fail_writes(0);
        unsafe { fh_migrated_free(r) };
        (rc, (!err.is_null()).then(|| message(err)))
    };
    let (rc, text) = migrate(99, 1);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(
        text.unwrap(),
        "bad-options: container 99 is not an FH_C_* value"
    );
    let (rc, text) = migrate(99, 0);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    assert!(text.unwrap().starts_with(r#"{"reportVersion":"#));
    // The report, then also the document that says so.
    let (rc, text) = migrate(FH_C_FASTA, 0b01);
    assert_eq!(rc, FH_E_RANGE);
    let text = text.unwrap();
    assert!(
        text.starts_with('{') && text.contains("handing the migrate report"),
        "{text}"
    );
    let (rc, text) = migrate(FH_C_FASTA, 0b11);
    assert_eq!(rc, FH_E_RANGE);
    assert_eq!(
        text.unwrap(),
        "out of memory: memory ran out handing the migrate report to the C caller"
    );
    assert_eq!(migrate(FH_C_FASTA, 0), (FH_OK, None));

    // The ledger.
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_bytes(
            e,
            FH_C_FASTA,
            data.as_ptr(),
            data.len(),
            ptr::null(),
            0,
            &mut r,
            &mut err,
        )
    };
    assert_eq!(rc, FH_OK);
    let (mut p, mut n) = (data.as_ptr(), 7usize);
    fail_writes(1);
    let rc = unsafe { fh_migrated_ledger_json(r, ptr::null(), 0, &mut p, &mut n, &mut err) };
    assert_eq!((rc, p.is_null(), n), (FH_E_RANGE, true, 0));
    assert!(message(err).contains("handing the ledger to the C caller"));
    let rc = unsafe { fh_migrated_ledger_json(r, ptr::null(), 0, &mut p, &mut n, &mut err) };
    assert_eq!(rc, FH_OK);
    unsafe { fh_migrated_free(r) };
    unsafe { fh_engine_free(e) };
}
