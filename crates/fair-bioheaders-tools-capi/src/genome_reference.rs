// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The genome reference check, D-08 (ABI 0.5).

use super::*;

/// genomeReference status (ABI 0.5): a comparison.
pub const FH_GENOME_REFERENCE_OK: i32 = 0;
/// The reference raises reading a genome: see `fh_genome_reference_raised`.
pub const FH_GENOME_REFERENCE_RAISED: i32 = 1;
/// An engine limit was reached reading a genome (the reference has none):
/// one diagnostic.
pub const FH_GENOME_REFERENCE_LIMIT: i32 = 2;

/// A genomeReference comparison (ABI 0.5; `Engine::genome_reference_result`).
pub struct fh_genome_reference {
    tag: u64,
    status: i32,
    genome_match: i32,
    detail: Bytes,
    matched: Vec<usize>,
    raised: Option<[Bytes; 2]>,
    raised_exact: bool,
    diagnostic: Option<Diag>,
}

fn genome_reference_out(
    result: Result<GenomeReferenceResult, HeaderReportError>,
) -> Result<fh_genome_reference, (fh_rc, String)> {
    let mut out = fh_genome_reference {
        tag: TAG_GENOME_REFERENCE,
        status: FH_GENOME_REFERENCE_OK,
        genome_match: FH_HR_MATCH_NONE,
        detail: Bytes::of(""),
        matched: Vec::new(),
        raised: None,
        raised_exact: false,
        diagnostic: None,
    };
    match result {
        Ok(r) => {
            out.genome_match = match r.status {
                GenomeMatch::Matched => FH_HR_MATCH_MATCHED,
                GenomeMatch::NotMatched => FH_HR_MATCH_NOT_MATCHED,
                GenomeMatch::NotChecked => FH_HR_MATCH_NOT_CHECKED,
            };
            out.detail = Bytes::of(&r.detail);
            out.matched = r.matched;
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out.status = FH_GENOME_REFERENCE_RAISED;
            out.raised = Some([Bytes::of(&python_type), Bytes::of(&message)]);
            out.raised_exact = message_exact;
        }
        Err(HeaderReportError::Limit(d)) => {
            out.status = FH_GENOME_REFERENCE_LIMIT;
            out.diagnostic = Some(project_diag(&d));
        }
        Err(HeaderReportError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(out)
}

/// The `genomeReference` check of `verify-links` (spec 007 D-08; ABI 0.5;
/// `Engine::genome_reference_result`), as Tools-Python
/// `cli.genome_reference_result(reference, parents)` decides it for genome
/// files read as `cli._parent(path)` reads them. No SeqCol digest is
/// computed: each supplied FHR genome's recorded `seqcol_id` (and
/// `accessionID.name`) is compared with the reference.
///
/// `ref_c` is FH_C_METADATA_JSON or FH_C_METADATA_YAML and `ref` a document
/// whose root is the `genomeReference` value (`Engine::read_document_value`:
/// UTF-8, the engine's reader and limits; unreadable is
/// FH_E_INVALID_ARGUMENT, and a reader limit reached is FH_OK with
/// FH_GENOME_REFERENCE_LIMIT, as a genome's is). `genomes` (NULL for none) holds each genome's
/// label (the path as the reference is given it; it appears in the detail)
/// and bytes, in order; its container is FH_C_AUTO for the reference's rule
/// (from the label's name: `fh_container_for_name`, possibly "unsupported
/// file type", which is never read) or FH_C_FASTA, FH_C_FHP_FASTA,
/// FH_C_GFA, FH_C_GFF3; a metadata container is FH_E_INVALID_ARGUMENT. A
/// comparison, a reference raise (FH_GENOME_REFERENCE_RAISED) and an engine
/// limit (FH_GENOME_REFERENCE_LIMIT) are FH_OK. A buffer genome is held in
/// memory by the caller for the call; a file slot (`fh_parent_set_add_file`,
/// ABI 0.6) is read in chunks during the call, in order: one that is not a
/// regular file is FH_E_INVALID_ARGUMENT, and one that cannot be opened or
/// read FH_E_IO, unless a genome before it already makes the reference
/// raise. The result owns copies of what it exposes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_genome_reference_result(
    e: *const fh_engine,
    ref_c: i32,
    reference: *const u8,
    ref_n: usize,
    genomes: *const fh_parent_set,
    out: *mut *mut fh_genome_reference,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = engine_of(e)?;
            let ref_container = match container(ref_c) {
                Some(c @ (Container::MetadataJson | Container::MetadataYaml)) => c,
                _ => {
                    return Err((
                        FH_E_INVALID_ARGUMENT,
                        "ref_c must be FH_C_METADATA_JSON or FH_C_METADATA_YAML".to_owned(),
                    ));
                }
            };
            let document = bytes_in(reference, ref_n).ok_or((
                FH_E_NULL_ARG,
                "reference is NULL with nonzero length".to_owned(),
            ))?;
            let value = match engine.engine.read_document_value(ref_container, document) {
                Ok(value) => value,
                Err(HeaderReportError::Engine(e)) => return Err(engine_failure(e)),
                Err(limit) => {
                    // A reader limit is the comparison's FH_GENOME_REFERENCE_LIMIT.
                    *out = Box::into_raw(Box::new(genome_reference_out(Err(limit))?));
                    return Ok(());
                }
            };
            let slots: &[ParentSlot] = if genomes.is_null() {
                &[]
            } else {
                &handle(genomes, TAG_PARENT_SET, |x| x.tag)
                    .map_err(|rc| (rc, "invalid parent set handle".to_owned()))?
                    .parents
            };
            let inputs = slots
                .iter()
                .map(|slot| {
                    let container = match slot.container {
                        Container::Auto => container_for_name(&slot.label),
                        c @ (Container::Fasta
                        | Container::FhpFasta
                        | Container::Gfa
                        | Container::Gff3) => Some(c),
                        _ => {
                            return Err((
                                FH_E_INVALID_ARGUMENT,
                                "a genome's container must be FH_C_AUTO, FH_C_FASTA, \
                                 FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3"
                                    .to_owned(),
                            ));
                        }
                    };
                    Ok(GenomeSource {
                        label: &slot.label,
                        container,
                        source: slot.source(),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let result = genome_reference_out(
                engine
                    .engine
                    .genome_reference_result_sources(&value, &inputs),
            )?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

fn genome_reference_of<'a>(
    r: *const fh_genome_reference,
) -> Result<&'a fh_genome_reference, fh_rc> {
    unsafe { handle(r, TAG_GENOME_REFERENCE, |x| x.tag) }
}

fn genome_reference_ok<'a>(
    r: *const fh_genome_reference,
) -> Result<&'a fh_genome_reference, fh_rc> {
    let x = genome_reference_of(r)?;
    if x.status != FH_GENOME_REFERENCE_OK {
        return Err(FH_E_RANGE);
    }
    Ok(x)
}

/// The status (FH_GENOME_REFERENCE_OK, _RAISED, _LIMIT; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_status(r: *const fh_genome_reference) -> i32 {
    plain(|| genome_reference_of(r).map_or(-1, |x| x.status))
}

/// The verdict (FH_HR_MATCH_MATCHED, _NOT_MATCHED, _NOT_CHECKED) and the
/// reference's detail text (borrowed). FH_E_RANGE unless
/// FH_GENOME_REFERENCE_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_match(
    r: *const fh_genome_reference,
    status: *mut i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        if status.is_null() || p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        match genome_reference_ok(r) {
            Ok(x) => {
                unsafe {
                    *status = x.genome_match;
                    x.detail.out(p, n);
                }
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Number of matching genomes (0 unless FH_GENOME_REFERENCE_OK).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_matched_count(r: *const fh_genome_reference) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        genome_reference_ok(r).map_or(0, |x| x.matched.len())
    }))
    .unwrap_or(0)
}

/// The `i`th matching genome's 0-based index in `genomes`, in call order
/// (the reference's matched paths, which `verify-links` counts as used).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_matched_at(
    r: *const fh_genome_reference,
    i: usize,
    index: *mut usize,
) -> fh_rc {
    plain(|| {
        if index.is_null() {
            return FH_E_NULL_ARG;
        }
        match genome_reference_ok(r) {
            Ok(x) => match x.matched.get(i) {
                Some(v) => {
                    unsafe { *index = *v };
                    FH_OK
                }
                None => FH_E_RANGE,
            },
            Err(rc) => rc,
        }
    })
}

/// What the reference raises (FH_HR_RAISED_TYPE: the Python exception type,
/// `YAMLError` for any PyYAML class; FH_HR_RAISED_MESSAGE: its text) and
/// whether the text is exactly the reference's (`exact`, 1 or 0; may be
/// NULL). FH_E_RANGE unless FH_GENOME_REFERENCE_RAISED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_raised(
    r: *const fh_genome_reference,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
    exact: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match genome_reference_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(raised) = x.raised.as_ref() else {
            return FH_E_RANGE;
        };
        let Some(text) = usize::try_from(field).ok().and_then(|i| raised.get(i)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe {
            if !exact.is_null() {
                *exact = i32::from(x.raised_exact);
            }
            text.out(p, n);
        }
        FH_OK
    })
}

/// The limit diagnostic's text fields; FH_E_RANGE unless
/// FH_GENOME_REFERENCE_LIMIT or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_diag_text(
    r: *const fh_genome_reference,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match genome_reference_of(r) {
        Ok(x) => diag_text_of(x.diagnostic.as_ref(), field, p, n),
        Err(rc) => rc,
    })
}

/// The limit diagnostic's integer fields (-1 absent); FH_E_RANGE unless
/// FH_GENOME_REFERENCE_LIMIT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_diag_int(
    r: *const fh_genome_reference,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| match genome_reference_of(r) {
        Ok(x) => diag_int_of(x.diagnostic.as_ref(), field, v),
        Err(rc) => rc,
    })
}

/// Release a genomeReference result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_free(r: *mut fh_genome_reference) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_GENOME_REFERENCE {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}
