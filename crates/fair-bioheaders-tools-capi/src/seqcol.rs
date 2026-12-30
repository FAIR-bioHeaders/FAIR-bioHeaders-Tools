// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SeqCol (ABI 0.5).

use super::*;

/// SeqCol status (ABI 0.5): the collection was computed.
pub const FH_SEQCOL_COMPUTED: i32 = 0;
/// The strip stage refused the FASTA's framing or gzip stream: one
/// diagnostic (the reference, which knows no FHR framing, reads such input
/// as data).
pub const FH_SEQCOL_REJECTED: i32 = 1;
/// The FASTA is not UTF-8: `fh_seqcol_message` is the reference's text.
pub const FH_SEQCOL_NOT_UTF8: i32 = 2;
/// SeqCol attributes (ABI 0.5), for `fh_seqcol_level1`.
pub const FH_SEQCOL_NAMES: i32 = 0;
pub const FH_SEQCOL_LENGTHS: i32 = 1;
pub const FH_SEQCOL_SEQUENCES: i32 = 2;

/// A SeqCol result (ABI 0.5; `Engine::seqcol_reader`).
pub struct fh_seqcol {
    tag: u64,
    status: i32,
    digest: Option<Bytes>,
    level1: Option<[Bytes; 3]>,
    names: Vec<Bytes>,
    lengths: Vec<u64>,
    sequences: Vec<Bytes>,
    warnings: Vec<Bytes>,
    message: Option<Bytes>,
    diagnostic: Option<Diag>,
}

/// Test-only fault injection: make the next SeqCol result's conversion fail
/// as when memory runs out (process-wide; see `tests/fault_injection.rs`).
#[cfg(feature = "fault-injection")]
#[doc(hidden)]
pub fn test_fail_seqcol_conversion(fail: bool) {
    FAIL_SEQCOL_CONVERSION.store(fail, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "fault-injection")]
static FAIL_SEQCOL_CONVERSION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `items` as NUL-terminated `Bytes`, moved and grown fallibly: `None`
/// when memory runs out (what was converted is dropped).
fn owned_bytes_list(items: Vec<String>) -> Option<Vec<Bytes>> {
    #[cfg(feature = "fault-injection")]
    if FAIL_SEQCOL_CONVERSION.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(items.len()).ok()?;
    for item in items {
        let mut bytes = item.into_bytes();
        bytes.try_reserve_exact(1).ok()?;
        bytes.push(0);
        out.push(Bytes(bytes));
    }
    Some(out)
}

fn seqcol_result(result: Result<SeqCol, SeqColError>) -> Result<fh_seqcol, (fh_rc, String)> {
    let mut out = fh_seqcol {
        tag: TAG_SEQCOL,
        status: FH_SEQCOL_COMPUTED,
        digest: None,
        level1: None,
        names: Vec::new(),
        lengths: Vec::new(),
        sequences: Vec::new(),
        warnings: Vec::new(),
        message: None,
        diagnostic: None,
    };
    match result {
        Ok(collection) => {
            let level1 = collection.level1();
            out.digest = Some(Bytes::of(&level1.digest()));
            out.level1 = Some([
                Bytes::of(&level1.names),
                Bytes::of(&level1.lengths),
                Bytes::of(&level1.sequences),
            ]);
            let records = collection.names.len();
            // The names and identifiers are moved, not copied, each grown
            // by its NUL fallibly, so the collection is never held twice
            // and memory that runs out here is FH_E_RANGE, as in the engine.
            let SeqCol {
                names,
                lengths,
                sequences,
                warnings,
            } = collection;
            out.lengths = lengths;
            match (|| {
                Some((
                    owned_bytes_list(names)?,
                    owned_bytes_list(sequences)?,
                    owned_bytes_list(warnings)?,
                ))
            })() {
                Some((names, sequences, warnings)) => {
                    out.names = names;
                    out.sequences = sequences;
                    out.warnings = warnings;
                }
                None => {
                    drop(out);
                    return Err((
                        FH_E_RANGE,
                        format!(
                            "memory ran out holding the sequence collection's {records} \
                             records in the result; use a host with more memory"
                        ),
                    ));
                }
            }
        }
        Err(SeqColError::Framing(d) | SeqColError::Limit(d)) => {
            out.status = FH_SEQCOL_REJECTED;
            out.diagnostic = Some(project_diag(&d));
        }
        Err(SeqColError::Data(message)) => {
            out.status = FH_SEQCOL_NOT_UTF8;
            out.message = Some(Bytes::of(&message));
        }
        // Running out of memory is the host's condition, not the file's.
        Err(SeqColError::OutOfMemory(message)) => return Err((FH_E_RANGE, message)),
        Err(SeqColError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(out)
}

/// The GA4GH SeqCol digests of a FASTA in memory (ABI 0.5;
/// `Engine::seqcol_bytes`): its FHR header skipped, gzip/BGZF decoded, the
/// records read as the reference (refget 0.14.0 / gtars 0.12.0) reads them.
/// A framing rejection (FH_SEQCOL_REJECTED) and input that is not UTF-8
/// (FH_SEQCOL_NOT_UTF8) are FH_OK. The result holds every record's name,
/// length and sequence digest: memory grows with the number of records and
/// the length of their names, never with the sequence, and is bounded by the
/// engine's seqcol_memory_bytes limit (FH_LIMIT_SEQCOL_MEMORY_BYTES, ABI 0.7; default
/// 2 GiB; 256 bytes per record plus twice its name; raise it with
/// fh_options_raise_limit), not by in_memory_decompressed_bytes; a
/// collection over it is FH_SEQCOL_REJECTED with the diagnostic
/// LIMIT.seqcol-memory-bytes, once the whole input was read. If
/// memory runs out below the limit, the call fails with FH_E_RANGE (a
/// condition of the host, not a verdict about the file), also when it runs
/// out moving the collection into the result.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_seqcol_bytes(
    e: *const fh_engine,
    data: *const u8,
    n: usize,
    out: *mut *mut fh_seqcol,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = engine_of(e)?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let result = seqcol_result(engine.engine.seqcol_bytes(input))?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

/// The SeqCol digests of a FASTA file, streamed (ABI 0.5; path as OS bytes;
/// `Engine::seqcol_reader`). Verdicts as `fh_engine_seqcol_bytes`; a file
/// that cannot be opened is FH_E_IO. Any readable file works, a FIFO
/// included (it is read once).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_seqcol_file(
    e: *const fh_engine,
    path: *const u8,
    n: usize,
    out: *mut *mut fh_seqcol,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = engine_of(e)?;
            let path = path_arg(path, n, "path")?;
            let file = std::fs::File::open(&path)
                .map_err(|e| (FH_E_IO, format!("{}: {e}", path.display())))?;
            let result = seqcol_result(engine.engine.seqcol_reader(file))?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

fn seqcol_of<'a>(r: *const fh_seqcol) -> Result<&'a fh_seqcol, fh_rc> {
    unsafe { handle(r, TAG_SEQCOL, |x| x.tag) }
}

/// The SeqCol status (FH_SEQCOL_COMPUTED, _REJECTED, _NOT_UTF8; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_status(r: *const fh_seqcol) -> i32 {
    plain(|| seqcol_of(r).map_or(-1, |x| x.status))
}

/// The level-0 (top-level) digest (borrowed); FH_E_RANGE unless computed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_digest(
    r: *const fh_seqcol,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.digest.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// A level-1 digest (FH_SEQCOL_NAMES, _LENGTHS, _SEQUENCES; borrowed);
/// FH_E_RANGE unless computed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_level1(
    r: *const fh_seqcol,
    attribute: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match seqcol_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(level1) = x.level1.as_ref() else {
            return FH_E_RANGE;
        };
        match usize::try_from(attribute).ok().and_then(|i| level1.get(i)) {
            Some(b) => unsafe { out_opt(Some(b), p, n) },
            None => FH_E_INVALID_ARGUMENT,
        }
    })
}

/// Number of records (0 unless computed, or for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_count(r: *const fh_seqcol) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        seqcol_of(r).map_or(0, |x| x.names.len())
    }))
    .unwrap_or(0)
}

/// Record `i`'s name (borrowed; UTF-8, possibly empty or repeated).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_name_at(
    r: *const fh_seqcol,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.names.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// Record `i`'s length in bytes of sequence; FH_E_RANGE past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_length_at(r: *const fh_seqcol, i: usize, v: *mut u64) -> fh_rc {
    plain(|| {
        let x = match seqcol_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        match x.lengths.get(i) {
            Some(length) => {
                unsafe { *v = *length };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}

/// Record `i`'s refget sequence identifier (`SQ.` + sha512t24u; borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_sequence_at(
    r: *const fh_seqcol,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.sequences.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// Number of warnings about the reading (the lone-CR notice; 0 otherwise).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_warning_count(r: *const fh_seqcol) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        seqcol_of(r).map_or(0, |x| x.warnings.len())
    }))
    .unwrap_or(0)
}

/// One warning (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_warning_at(
    r: *const fh_seqcol,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.warnings.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// The reference's message (borrowed); FH_E_RANGE unless FH_SEQCOL_NOT_UTF8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_message(
    r: *const fh_seqcol,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.message.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// The framing diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER);
/// FH_E_RANGE unless FH_SEQCOL_REJECTED or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_diag_text(
    r: *const fh_seqcol,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => diag_text_of(x.diagnostic.as_ref(), field, p, n),
        Err(rc) => rc,
    })
}

/// The framing diagnostic's integer fields (FH_DIAG_SEVERITY..; -1 absent);
/// FH_E_RANGE unless FH_SEQCOL_REJECTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_diag_int(r: *const fh_seqcol, field: i32, v: *mut i64) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => diag_int_of(x.diagnostic.as_ref(), field, v),
        Err(rc) => rc,
    })
}

/// Release a SeqCol result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_free(r: *mut fh_seqcol) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_SEQCOL {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}
