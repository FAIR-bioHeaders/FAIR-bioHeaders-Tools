// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tools#319 through the C ABI: a header block over both
//! `FH_LIMIT_HEADER_BYTES` and `FH_LIMIT_IN_MEMORY_DECOMPRESSED_BYTES` reports
//! the limit crossed first in byte order (header byte H + 1 against
//! M / 3 + 1, the header limit on a tie), from a buffer, a file and a stream
//! fed pieces of every size, verify and strip, plain and gzip. The engine's
//! own sweep over every stream is `fair-bioheaders-tools/tests/limit_order.rs`.

use fhcore::*;
use std::io::Write;
use std::ptr;

const HEADER: &str = "LIMIT.header-bytes";
const MEMORY: &str = "LIMIT.in-memory-decompressed-bytes";

fn bytes_of(p: *const u8, n: usize) -> Vec<u8> {
    if n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(p, n) }.to_vec()
    }
}

fn engine(header_bytes: u64, memory: u64) -> (*mut fh_engine, *mut fh_options) {
    let mut o = ptr::null_mut();
    unsafe { fh_options_new(&mut o) };
    assert_eq!(
        unsafe { fh_options_set_limit(o, FH_LIMIT_HEADER_BYTES, header_bytes) },
        FH_OK
    );
    assert_eq!(
        unsafe { fh_options_set_limit(o, FH_LIMIT_IN_MEMORY_DECOMPRESSED_BYTES, memory) },
        FH_OK
    );
    let mut e = ptr::null_mut();
    assert_eq!(unsafe { fh_engine_new(o, &mut e, ptr::null_mut()) }, FH_OK);
    (e, o)
}

/// The first diagnostic's code of a verify result, which is freed.
fn result_code(r: *mut fh_result) -> String {
    let (mut p, mut n) = (ptr::null(), 0);
    assert_eq!(
        unsafe { fh_diag_text(r, 0, FH_DIAG_CODE, &mut p, &mut n) },
        FH_OK
    );
    let code = String::from_utf8(bytes_of(p, n)).unwrap();
    assert_eq!(unsafe { fh_result_outcome(r) }, FH_OUTCOME_LIMIT);
    unsafe { fh_result_free(r) };
    code
}

fn strip_code(r: *mut fh_strip) -> String {
    let (mut p, mut n) = (ptr::null(), 0);
    assert_eq!(
        unsafe { fh_strip_diag_text(r, FH_DIAG_CODE, &mut p, &mut n) },
        FH_OK
    );
    let code = String::from_utf8(bytes_of(p, n)).unwrap();
    unsafe { fh_strip_free(r) };
    code
}

fn fasta() -> Vec<u8> {
    let mut out = b";~short: x\n;~note: ".to_vec();
    let mut x = 11u64;
    for _ in 0..1100 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        out.push(b'a' + ((x >> 33) % 26) as u8);
    }
    out.extend_from_slice(b"\n>s\nACGT\n");
    out
}

#[test]
fn the_first_limit_crossed_through_the_abi() {
    let plain = fasta();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&plain).unwrap();
    let gz = gz.finish().unwrap();
    let dir = std::env::temp_dir().join(format!("fh-abi-319-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (header_bytes, memory, want) in [
        (300, 2700, HEADER), // header byte 301, in-memory byte 901
        (900, 900, MEMORY),  // in-memory byte 301, header byte 901
        (300, 900, HEADER),  // both at byte 301
        (300, 899, MEMORY),  // in-memory byte 300
        (300, 903, HEADER),  // in-memory byte 302
    ] {
        let (e, o) = engine(header_bytes, memory);
        for (transport, data) in [("plain", &plain), ("gzip", &gz)] {
            let context = format!("{transport}, header {header_bytes}, memory {memory}");
            let input = dir.join(transport);
            std::fs::write(&input, data).unwrap();
            let input = input.to_str().unwrap().as_bytes().to_vec();
            let output = dir.join("out");
            let output = output.to_str().unwrap().as_bytes().to_vec();
            for op in [FH_OP_VALIDATE, FH_OP_VERIFY] {
                let mut r = ptr::null_mut();
                let rc = unsafe {
                    fh_verify_bytes(
                        e,
                        op,
                        FH_C_FASTA,
                        data.as_ptr(),
                        data.len(),
                        &mut r,
                        ptr::null_mut(),
                    )
                };
                assert_eq!(rc, FH_OK);
                assert_eq!(result_code(r), want, "fh_verify_bytes {context}");
                let mut r = ptr::null_mut();
                let rc = unsafe {
                    fh_verify_file(
                        e,
                        op,
                        FH_C_FASTA,
                        input.as_ptr(),
                        input.len(),
                        &mut r,
                        ptr::null_mut(),
                    )
                };
                assert_eq!(rc, FH_OK);
                assert_eq!(result_code(r), want, "fh_verify_file {context}");
                for size in 1..=data.len() {
                    let mut s = ptr::null_mut();
                    unsafe { fh_stream_new(e, op, FH_C_FASTA, &mut s, ptr::null_mut()) };
                    for chunk in data.chunks(size) {
                        let mut complete = 0;
                        let rc = unsafe {
                            fh_stream_feed(
                                s,
                                chunk.as_ptr(),
                                chunk.len(),
                                &mut complete,
                                ptr::null_mut(),
                            )
                        };
                        assert_eq!(rc, FH_OK);
                        if complete == 1 {
                            break;
                        }
                    }
                    let mut r = ptr::null_mut();
                    assert_eq!(
                        unsafe { fh_stream_finish(s, &mut r, ptr::null_mut()) },
                        FH_OK
                    );
                    unsafe { fh_stream_free(s) };
                    assert_eq!(result_code(r), want, "stream {context}, pieces of {size}");
                }
            }
            let mut r = ptr::null_mut();
            let rc = unsafe {
                fh_engine_strip_bytes(
                    e,
                    FH_C_FASTA,
                    data.as_ptr(),
                    data.len(),
                    &mut r,
                    ptr::null_mut(),
                )
            };
            assert_eq!(rc, FH_OK);
            assert_eq!(strip_code(r), want, "fh_engine_strip_bytes {context}");
            let mut r = ptr::null_mut();
            let rc = unsafe {
                fh_engine_strip_file(
                    e,
                    FH_C_FASTA,
                    input.as_ptr(),
                    input.len(),
                    output.as_ptr(),
                    output.len(),
                    &mut r,
                    ptr::null_mut(),
                )
            };
            assert_eq!(rc, FH_OK);
            assert_eq!(strip_code(r), want, "fh_engine_strip_file {context}");
        }
        unsafe {
            fh_engine_free(e);
            fh_options_free(o);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn engine_with(limits: &[(i32, u64)]) -> (*mut fh_engine, *mut fh_options) {
    let mut o = ptr::null_mut();
    unsafe { fh_options_new(&mut o) };
    for (kind, value) in limits {
        assert_eq!(unsafe { fh_options_set_limit(o, *kind, *value) }, FH_OK);
    }
    let mut e = ptr::null_mut();
    assert_eq!(unsafe { fh_engine_new(o, &mut e, ptr::null_mut()) }, FH_OK);
    (e, o)
}

/// A metadata file over both `FH_LIMIT_METADATA_BYTES` and the in-memory
/// limit reports the first crossed (byte limit + 1 each;
/// `LIMIT.metadata-bytes` on a tie), from a buffer, a file and a stream.
#[test]
fn metadata_reports_the_first_limit_crossed_through_the_abi() {
    let mut yaml = b"schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\ndescription: ".to_vec();
    yaml.extend_from_slice(&fasta()[20..720]);
    yaml.push(b'\n');
    let dir = std::env::temp_dir().join(format!("fh-abi-319-meta-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("m.yaml");
    std::fs::write(&path, &yaml).unwrap();
    let path = path.to_str().unwrap().as_bytes().to_vec();
    for (metadata, memory, want) in [
        (600, 400, MEMORY),
        (400, 600, "LIMIT.metadata-bytes"),
        (400, 400, "LIMIT.metadata-bytes"),
        (401, 400, MEMORY),
    ] {
        let (e, o) = engine_with(&[
            (FH_LIMIT_METADATA_BYTES, metadata),
            (FH_LIMIT_IN_MEMORY_DECOMPRESSED_BYTES, memory),
        ]);
        for op in [FH_OP_VALIDATE, FH_OP_VERIFY] {
            let c = FH_C_METADATA_YAML;
            let mut r = ptr::null_mut();
            let rc = unsafe {
                fh_verify_bytes(e, op, c, yaml.as_ptr(), yaml.len(), &mut r, ptr::null_mut())
            };
            assert_eq!(rc, FH_OK);
            assert_eq!(result_code(r), want, "bytes {metadata} {memory}");
            let mut r = ptr::null_mut();
            let rc = unsafe {
                fh_verify_file(e, op, c, path.as_ptr(), path.len(), &mut r, ptr::null_mut())
            };
            assert_eq!(rc, FH_OK);
            assert_eq!(result_code(r), want, "file {metadata} {memory}");
            for size in [1, 7, 399, 400, 401, yaml.len()] {
                let mut s = ptr::null_mut();
                unsafe { fh_stream_new(e, op, c, &mut s, ptr::null_mut()) };
                for chunk in yaml.chunks(size) {
                    let mut complete = 0;
                    let rc = unsafe {
                        fh_stream_feed(
                            s,
                            chunk.as_ptr(),
                            chunk.len(),
                            &mut complete,
                            ptr::null_mut(),
                        )
                    };
                    assert_eq!(rc, FH_OK);
                }
                let mut r = ptr::null_mut();
                assert_eq!(
                    unsafe { fh_stream_finish(s, &mut r, ptr::null_mut()) },
                    FH_OK
                );
                unsafe { fh_stream_free(s) };
                assert_eq!(result_code(r), want, "stream {metadata} {memory} {size}");
            }
        }
        unsafe {
            fh_engine_free(e);
            fh_options_free(o);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The FHGM model check frames its carrier under the reader's limits,
/// the in-memory one included, so it reports what verify reports.
#[test]
fn fhgm_reports_the_first_limit_crossed_through_the_abi() {
    let mut carrier = b"##gff-version 3\n#~short: x\n#~note: ".to_vec();
    carrier.extend_from_slice(&fasta()[20..1110]);
    carrier.extend_from_slice(b"\nchr1\t.\tgene\t1\t4\t.\t+\t.\tID=g\n");
    for (header_bytes, memory, want) in [
        (900, 900, MEMORY),
        (300, 2700, HEADER),
        (300, 900, HEADER),
        (1 << 20, 900, MEMORY),
    ] {
        let (e, o) = engine(header_bytes, memory);
        let mut r = ptr::null_mut();
        let rc = unsafe {
            fh_engine_fhgm_check_models(
                e,
                carrier.as_ptr(),
                carrier.len(),
                ptr::null(),
                ptr::null(),
                0,
                FH_FHGM_NATIVE,
                FH_FHGM_ENABLED,
                &mut r,
                ptr::null_mut(),
            )
        };
        assert_eq!(rc, FH_OK);
        assert_eq!(unsafe { fh_fhgm_status(r) }, FH_FHGM_LIMIT);
        let (mut p, mut n) = (ptr::null(), 0);
        assert_eq!(
            unsafe { fh_fhgm_diag_text(r, FH_DIAG_CODE, &mut p, &mut n) },
            FH_OK
        );
        assert_eq!(bytes_of(p, n), want.as_bytes(), "{header_bytes} {memory}");
        unsafe {
            fh_fhgm_free(r);
            fh_engine_free(e);
            fh_options_free(o);
        }
    }
}
