// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Writers: combine, convert and vital stats (ABI 0.3).

use super::*;

/// Combine and convert status (ABI 0.3).
pub const FH_WRITTEN_OK: i32 = 0;
pub const FH_WRITTEN_REJECTED: i32 = 1;
/// Combine and convert text fields (ABI 0.3).
pub const FH_WRITTEN_HEADER_TYPE: i32 = 0;
pub const FH_WRITTEN_CHECKSUM: i32 = 1;
/// vitalStats status (ABI 0.3).
pub const FH_STATS_COMPUTED: i32 = 0;
pub const FH_STATS_REJECTED: i32 = 1;
pub const FH_STATS_NO_STATS: i32 = 2;
/// vitalStats fields (ABI 0.3; contig N50..L90 absent when every base is N,
/// GC absent without A/C/G/T/U).
pub const FH_STATS_TOTAL_BASE_PAIRS: i32 = 0;
pub const FH_STATS_NUMBER_CONTIGS: i32 = 1;
pub const FH_STATS_NUMBER_SCAFFOLDS: i32 = 2;
pub const FH_STATS_N50: i32 = 3;
pub const FH_STATS_L50: i32 = 4;
pub const FH_STATS_N90: i32 = 5;
pub const FH_STATS_L90: i32 = 6;
pub const FH_STATS_SCAFFOLD_N50: i32 = 7;
pub const FH_STATS_SCAFFOLD_L50: i32 = 8;
pub const FH_STATS_SCAFFOLD_N90: i32 = 9;
pub const FH_STATS_SCAFFOLD_L90: i32 = 10;
/// `gcContent` in hundredths of a percent, halves rounded up.
pub const FH_STATS_GC_HUNDREDTHS: i32 = 11;

/// A combine or convert result (ABI 0.3). A rejection is a verdict: status
/// `FH_WRITTEN_REJECTED` with one diagnostic and no output.
pub struct fh_written {
    tag: u64,
    status: i32,
    output: Option<Bytes>,
    texts: [Option<Bytes>; 2],
    output_bytes: u64,
    diagnostics: Vec<Diag>,
}

/// A vitalStats result (ABI 0.3).
pub struct fh_stats {
    tag: u64,
    status: i32,
    values: [Option<u64>; 12],
    warnings: Vec<Bytes>,
    message: Option<Bytes>,
    diagnostic: Option<Diag>,
}

pub(crate) fn engine_failure(e: EngineError) -> (fh_rc, String) {
    (engine_code(&e), e.to_string())
}

fn written_rejected(diagnostic: &Diagnostic) -> fh_written {
    fh_written {
        tag: TAG_WRITTEN,
        status: FH_WRITTEN_REJECTED,
        output: None,
        texts: [None, None],
        output_bytes: 0,
        diagnostics: vec![project_diag(diagnostic)],
    }
}

fn written_ok(
    output: Option<&[u8]>,
    header_type: &str,
    checksum: Option<&str>,
    output_bytes: u64,
    warnings: &[Diagnostic],
) -> fh_written {
    fh_written {
        tag: TAG_WRITTEN,
        status: FH_WRITTEN_OK,
        output: output.map(Bytes::new),
        texts: [Some(Bytes::of(header_type)), checksum.map(Bytes::of)],
        output_bytes,
        diagnostics: warnings.iter().map(project_diag).collect(),
    }
}

fn combined_result(result: Result<Combined, CombineError>) -> Result<fh_written, (fh_rc, String)> {
    match result {
        Ok(c) => Ok(written_ok(
            Some(&c.output),
            &c.header_type,
            Some(&c.checksum),
            c.output.len() as u64,
            &c.warnings,
        )),
        Err(CombineError::Rejected(d)) => Ok(written_rejected(&d)),
        // Running out of memory is the host's condition, not a verdict.
        Err(CombineError::OutOfMemory(m)) => Err((FH_E_RANGE, m)),
        Err(CombineError::Engine(e)) => Err(engine_failure(e)),
    }
}

pub(crate) fn sequence_container(c: i32) -> Result<Container, (fh_rc, String)> {
    container(c)
        .filter(|c| {
            matches!(
                c,
                Container::Fasta | Container::FhpFasta | Container::Gfa | Container::Gff3
            )
        })
        .ok_or((
            FH_E_INVALID_ARGUMENT,
            "the sequence container must be FH_C_FASTA, FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3"
                .to_owned(),
        ))
}

fn explicit_container(c: i32, what: &str) -> Result<Container, (fh_rc, String)> {
    container(c).filter(|c| *c != Container::Auto).ok_or((
        FH_E_INVALID_ARGUMENT,
        format!("{what} must be an explicit container (not FH_C_AUTO)"),
    ))
}

pub(crate) unsafe fn path_arg(
    p: *const u8,
    n: usize,
    what: &str,
) -> Result<std::path::PathBuf, (fh_rc, String)> {
    let bytes = unsafe { bytes_in(p, n) }.ok_or((FH_E_NULL_ARG, format!("{what} is NULL")))?;
    os_path(bytes, what)
}

/// Combine metadata with a sequence in memory (ABI 0.3;
/// `Engine::combine_bytes`). `meta_c` is a metadata container or a sequence
/// container whose header is read; `seq_c` is FH_C_FASTA, FH_C_FHP_FASTA,
/// FH_C_GFA or FH_C_GFF3. The sequence may be gzip/BGZF; the output is
/// plain. A rejection is FH_OK with status FH_WRITTEN_REJECTED and one
/// diagnostic. Restamping a file is this call with the file as both inputs.
/// Memory that runs out holding the output is FH_E_RANGE (a call failure,
/// not a verdict).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_combine_bytes(
    e: *const fh_engine,
    meta_c: i32,
    meta: *const u8,
    meta_n: usize,
    seq_c: i32,
    seq: *const u8,
    seq_n: usize,
    out: *mut *mut fh_written,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let engine = handle(e, TAG_ENGINE, |x| x.tag)
                .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
            let meta_c = explicit_container(meta_c, "the metadata container")?;
            let seq_c = sequence_container(seq_c)?;
            let meta = bytes_in(meta, meta_n)
                .ok_or((FH_E_NULL_ARG, "meta is NULL with nonzero length".to_owned()))?;
            let seq = bytes_in(seq, seq_n)
                .ok_or((FH_E_NULL_ARG, "seq is NULL with nonzero length".to_owned()))?;
            let result = engine.engine.combine_bytes(meta, meta_c, seq, seq_c);
            *out = Box::into_raw(Box::new(combined_result(result)?));
            Ok(())
        })
    }
}

/// Combine path to path (ABI 0.3; paths as OS bytes). The metadata is read
/// streaming (a sequence file used as metadata is read to its end); the
/// sequence is read twice, hashed with SHA-512/256 once, and its second read
/// is checked against a keyed digest of the first. All-or-nothing as
/// `fh_engine_strip_file`: a temporary file in the target's directory
/// replaces the output only on success (a symbolic-link output is followed
/// and kept). Written in place, NOT all-or-nothing, as `fh_engine_strip_file`
/// does: a non-regular output, an existing output whose directory is not
/// writable, and a standard-output or -error descriptor path (other
/// descriptor paths naming a regular file are FH_E_INVALID_ARGUMENT). On a rejection (FH_WRITTEN_REJECTED) or a
/// call error an existing replaced output is untouched and no stray file is
/// left; an in-place output may retain partial bytes after a late failure.
/// FH_E_INVALID_ARGUMENT before the sequence is read: an output that
/// is the sequence or the metadata file (same path, hard or symbolic link),
/// a directory metadata file or sequence, a sequence that is not a regular
/// file (it is read twice), or a bad container. A sequence that changed
/// between the two reads also gives FH_E_INVALID_ARGUMENT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_combine_file(
    e: *const fh_engine,
    meta_c: i32,
    meta_path: *const u8,
    meta_n: usize,
    seq_c: i32,
    seq_path: *const u8,
    seq_n: usize,
    out_path: *const u8,
    out_n: usize,
    out: *mut *mut fh_written,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let engine = handle(e, TAG_ENGINE, |x| x.tag)
                .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
            let meta_c = explicit_container(meta_c, "the metadata container")?;
            let seq_c = sequence_container(seq_c)?;
            let meta = path_arg(meta_path, meta_n, "meta_path")?;
            let seq = path_arg(seq_path, seq_n, "seq_path")?;
            let target = path_arg(out_path, out_n, "out_path")?;
            let result = engine
                .engine
                .read_metadata_path(meta_c, &meta)
                .and_then(|record| {
                    engine
                        .engine
                        .combine_path(&record, &seq, seq_c, &target, &[meta.as_path()])
                });
            let written = match result {
                Ok(s) => written_ok(
                    None,
                    &s.header_type,
                    Some(&s.checksum),
                    s.output_bytes,
                    &s.warnings,
                ),
                Err(CombineError::Rejected(d)) => written_rejected(&d),
                Err(CombineError::OutOfMemory(m)) => return Err((FH_E_RANGE, m)),
                Err(CombineError::Engine(e)) => return Err(engine_failure(e)),
            };
            *out = Box::into_raw(Box::new(written));
            Ok(())
        })
    }
}

/// Convert metadata in memory (ABI 0.3; `Engine::convert_bytes`). `from_c`
/// is any container but FH_C_AUTO (a sequence container reads that file's
/// header); `to_c` is FH_C_METADATA_YAML, FH_C_METADATA_JSON, FH_C_FASTA,
/// FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3. The record is validated, not
/// stamped. A rejection is FH_OK with status FH_WRITTEN_REJECTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_convert_bytes(
    e: *const fh_engine,
    from_c: i32,
    data: *const u8,
    n: usize,
    to_c: i32,
    out: *mut *mut fh_written,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let engine = handle(e, TAG_ENGINE, |x| x.tag)
                .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
            let from_c = explicit_container(from_c, "the input container")?;
            let to_c = explicit_container(to_c, "the output container")?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let written = match engine.engine.convert_bytes(input, from_c, to_c) {
                Ok(c) => written_ok(
                    Some(&c.output),
                    &c.header_type,
                    None,
                    c.output.len() as u64,
                    &c.warnings,
                ),
                Err(CombineError::Rejected(d)) => written_rejected(&d),
                Err(CombineError::OutOfMemory(m)) => return Err((FH_E_RANGE, m)),
                Err(CombineError::Engine(e)) => return Err(engine_failure(e)),
            };
            *out = Box::into_raw(Box::new(written));
            Ok(())
        })
    }
}

/// The combine/convert status (0 written, 1 rejected; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_status(r: *const fh_written) -> i32 {
    plain(|| match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
        Ok(result) => result.status,
        Err(_) => -1,
    })
}

/// The output (borrowed); FH_E_RANGE when rejected or written to a file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_output(
    r: *const fh_written,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(result.output.as_ref(), p, n) }
    })
}

/// Text fields (0 header type, 1 stamped checksum); FH_E_RANGE when rejected, or for a convert's checksum.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_text(
    r: *const fh_written,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(slot) = usize::try_from(field)
            .ok()
            .and_then(|f| result.texts.get(f))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { out_opt(slot.as_ref(), p, n) }
    })
}

/// Bytes of output produced (in memory or written to the file; 0 when rejected).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_output_bytes(r: *const fh_written, v: *mut u64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe { *v = result.output_bytes };
        FH_OK
    })
}

/// Number of diagnostics: the warnings, or the one rejection (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_diagnostic_count(r: *const fh_written) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x.diagnostics.len(),
            Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

/// A diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_diag_text(
    r: *const fh_written,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(d) = result.diagnostics.get(i) else {
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// A diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_PARENT_INDEX; -1 absent).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_diag_int(
    r: *const fh_written,
    i: usize,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = result.diagnostics.get(i) else {
            return FH_E_RANGE;
        };
        match d.int(field) {
            Ok(value) => {
                unsafe { *v = value };
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Release a combine/convert result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_free(r: *mut fh_written) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_WRITTEN {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

fn stats_result(
    result: Result<(VitalStats, Vec<String>), VitalStatsError>,
) -> Result<fh_stats, (fh_rc, String)> {
    let mut stats = fh_stats {
        tag: TAG_STATS,
        status: FH_STATS_COMPUTED,
        values: [None; 12],
        warnings: Vec::new(),
        message: None,
        diagnostic: None,
    };
    match result {
        Ok((v, warnings)) => {
            let contig = v.contig_nx.map(|x| x.map(Some)).unwrap_or([None; 4]);
            let [sn50, sl50, sn90, sl90] = v.scaffold_nx;
            stats.values = [
                Some(v.total_base_pairs),
                Some(v.number_contigs),
                Some(v.number_scaffolds),
                contig[0],
                contig[1],
                contig[2],
                contig[3],
                Some(sn50),
                Some(sl50),
                Some(sn90),
                Some(sl90),
                v.gc_hundredths,
            ];
            stats.warnings = warnings.iter().map(|w| Bytes::of(w)).collect();
        }
        Err(VitalStatsError::Framing(d)) => {
            stats.status = FH_STATS_REJECTED;
            stats.diagnostic = Some(project_diag(&d));
        }
        Err(VitalStatsError::Data(message)) => {
            stats.status = FH_STATS_NO_STATS;
            stats.message = Some(Bytes::of(&message));
        }
        Err(VitalStatsError::Engine(e)) => return Err(engine_failure(e)),
        // Memory that ran out is the host's condition, not the file's
        // (natively only an allocation that failed, which before aborted).
        Err(VitalStatsError::OutOfMemory(message)) => return Err((FH_E_RANGE, message)),
    }
    Ok(stats)
}

/// vitalStats of a FASTA in memory (ABI 0.3; `Engine::vital_stats_bytes`):
/// its FHR header skipped, gzip/BGZF decoded. A framing rejection
/// (FH_STATS_REJECTED, one diagnostic) and data without statistics
/// (FH_STATS_NO_STATS, the reference's message without its `--stats-from: `
/// prefix) are FH_OK. Memory that runs out is FH_E_RANGE (a call failure,
/// not a verdict), not an abort.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_vital_stats_bytes(
    e: *const fh_engine,
    data: *const u8,
    n: usize,
    out: *mut *mut fh_stats,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let engine = handle(e, TAG_ENGINE, |x| x.tag)
                .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let stats = stats_result(engine.engine.vital_stats_bytes(input))?;
            *out = Box::into_raw(Box::new(stats));
            Ok(())
        })
    }
}

/// vitalStats of a FASTA file, streamed (ABI 0.3; path as OS bytes;
/// `Engine::vital_stats_reader`). Verdicts as `fh_engine_vital_stats_bytes`;
/// a file that cannot be opened is FH_E_IO. Memory that runs out is
/// FH_E_RANGE (a call failure, not a verdict), not an abort.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_vital_stats_file(
    e: *const fh_engine,
    path: *const u8,
    n: usize,
    out: *mut *mut fh_stats,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let engine = handle(e, TAG_ENGINE, |x| x.tag)
                .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
            let path = path_arg(path, n, "path")?;
            let file = std::fs::File::open(&path)
                .map_err(|e| (FH_E_IO, format!("{}: {e}", path.display())))?;
            let stats = stats_result(engine.engine.vital_stats_reader(file))?;
            *out = Box::into_raw(Box::new(stats));
            Ok(())
        })
    }
}

/// The vitalStats status (0 computed, 1 framing rejected, 2 no statistics; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_status(r: *const fh_stats) -> i32 {
    plain(|| match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
        Ok(result) => result.status,
        Err(_) => -1,
    })
}

/// A statistic (FH_STATS_TOTAL_BASE_PAIRS..FH_STATS_GC_HUNDREDTHS); FH_E_RANGE when absent or not computed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_value(r: *const fh_stats, field: i32, v: *mut u64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(slot) = usize::try_from(field)
            .ok()
            .and_then(|f| result.values.get(f))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        match slot {
            Some(value) => {
                unsafe { *v = *value };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}

/// Number of warnings (records without bases; 0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_warning_count(r: *const fh_stats) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x.warnings.len(),
            Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

/// One warning (borrowed), without the `--stats-from: ` prefix.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_warning_at(
    r: *const fh_stats,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(result.warnings.get(i), p, n) }
    })
}

/// The data message of FH_STATS_NO_STATS (borrowed); FH_E_RANGE otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_message(
    r: *const fh_stats,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(result.message.as_ref(), p, n) }
    })
}

/// The framing diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER); FH_E_RANGE unless FH_STATS_REJECTED or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_diag_text(
    r: *const fh_stats,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(d) = result.diagnostic.as_ref() else {
            if p.is_null() || n.is_null() {
                return FH_E_NULL_ARG;
            }
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// The framing diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_PARENT_INDEX; -1 absent); FH_E_RANGE unless FH_STATS_REJECTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_diag_int(r: *const fh_stats, field: i32, v: *mut i64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = result.diagnostic.as_ref() else {
            return FH_E_RANGE;
        };
        match d.int(field) {
            Ok(value) => {
                unsafe { *v = value };
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Release a vitalStats result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_free(r: *mut fh_stats) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_STATS {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}
