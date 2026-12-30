// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! GFF3 header report (ABI 0.4).

use super::*;

/// GFF3 header report status (ABI 0.4).
pub const FH_HEADER_REPORT_OK: i32 = 0;
/// The reference raises: see `fh_header_report_raised`.
pub const FH_HEADER_REPORT_RAISED: i32 = 1;
/// An engine limit was reached (the reference has none): one diagnostic.
pub const FH_HEADER_REPORT_LIMIT: i32 = 2;
/// The checks of a report (ABI 0.4; HDR-004, -006, -005, -007, -008).
pub const FH_HR_PLACEMENT: i32 = 0;
pub const FH_HR_YAML: i32 = 1;
pub const FH_HR_CHECKSUM: i32 = 2;
pub const FH_HR_SCHEMA: i32 = 3;
pub const FH_HR_GENOME_LINK: i32 = 4;
/// A check's `ok` (ABI 0.4): passed, failed, not checked.
pub const FH_HR_OK_TRUE: i32 = 1;
pub const FH_HR_OK_FALSE: i32 = 0;
pub const FH_HR_OK_NONE: i32 = -1;
/// The HDR-009 genome match (ABI 0.4; FH_HR_MATCH_NONE without a comparison).
pub const FH_HR_MATCH_NONE: i32 = -1;
pub const FH_HR_MATCH_MATCHED: i32 = 0;
pub const FH_HR_MATCH_NOT_MATCHED: i32 = 1;
pub const FH_HR_MATCH_NOT_CHECKED: i32 = 2;
/// A genome whose name the reference does not read ("unsupported file
/// type"), for `genome_c` (ABI 0.4).
pub const FH_C_UNSUPPORTED: i32 = -1;
/// `fh_header_report_raised` fields (ABI 0.4).
pub const FH_HR_RAISED_TYPE: i32 = 0;
pub const FH_HR_RAISED_MESSAGE: i32 = 1;

const HR_CHECKS: [&str; 5] = ["placement", "yaml", "checksum", "schema", "genome_link"];

/// A GFF3 header report (ABI 0.4; `Engine::gff3_header_report`).
pub struct fh_header_report {
    tag: u64,
    status: i32,
    present: bool,
    header_type: Option<Bytes>,
    checks: [(i32, Bytes, bool); 5],
    genome_match: i32,
    genome_detail: Bytes,
    warnings: Vec<Bytes>,
    raised: Option<[Bytes; 2]>,
    raised_exact: bool,
    reference_raises: Option<[Bytes; 2]>,
    diagnostic: Option<Diag>,
}

fn header_report_result(
    result: Result<HeaderReport, HeaderReportError>,
) -> Result<fh_header_report, (fh_rc, String)> {
    let none = || (FH_HR_OK_NONE, Bytes::of(""), false);
    let mut out = fh_header_report {
        tag: TAG_HEADER_REPORT,
        status: FH_HEADER_REPORT_OK,
        present: false,
        header_type: None,
        checks: [none(), none(), none(), none(), none()],
        genome_match: FH_HR_MATCH_NONE,
        genome_detail: Bytes::of(""),
        warnings: Vec::new(),
        raised: None,
        raised_exact: false,
        reference_raises: None,
        diagnostic: None,
    };
    match result {
        Ok(r) => {
            out.present = r.present;
            out.header_type = r.header_type.as_deref().map(Bytes::of);
            let checks = [
                &r.placement,
                &r.yaml,
                &r.checksum,
                &r.schema,
                &r.genome_link,
            ];
            for (i, check) in checks.iter().enumerate() {
                let ok = match check.ok {
                    Some(true) => FH_HR_OK_TRUE,
                    Some(false) => FH_HR_OK_FALSE,
                    None => FH_HR_OK_NONE,
                };
                out.checks[i] = (
                    ok,
                    Bytes::of(&check.message),
                    r.inexact.contains(&HR_CHECKS[i]),
                );
            }
            out.genome_match = match r.genome_match {
                None => FH_HR_MATCH_NONE,
                Some(GenomeMatch::Matched) => FH_HR_MATCH_MATCHED,
                Some(GenomeMatch::NotMatched) => FH_HR_MATCH_NOT_MATCHED,
                Some(GenomeMatch::NotChecked) => FH_HR_MATCH_NOT_CHECKED,
            };
            out.genome_detail = Bytes::of(&r.genome_detail);
            out.warnings = r.warnings.iter().map(|w| Bytes::of(w)).collect();
            out.reference_raises = r
                .reference_raises
                .as_ref()
                .map(|(kind, message)| [Bytes::of(kind), Bytes::of(message)]);
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out.status = FH_HEADER_REPORT_RAISED;
            out.raised = Some([Bytes::of(&python_type), Bytes::of(&message)]);
            out.raised_exact = message_exact;
        }
        Err(HeaderReportError::Limit(d)) => {
            out.status = FH_HEADER_REPORT_LIMIT;
            out.diagnostic = Some(project_diag(&d));
        }
        Err(HeaderReportError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(out)
}

unsafe fn text_arg<'a>(p: *const u8, n: usize, what: &str) -> Result<&'a str, (fh_rc, String)> {
    if p.is_null() {
        return Err((FH_E_NULL_ARG, format!("{what} is NULL")));
    }
    let bytes = unsafe { bytes_in(p, n) }.ok_or((FH_E_NULL_ARG, format!("{what} is NULL")))?;
    std::str::from_utf8(bytes).map_err(|_| (FH_E_INVALID_ARGUMENT, format!("{what} is not UTF-8")))
}

/// The FHGFF3 header report of a GFF3 file in memory (ABI 0.4;
/// `Engine::gff3_header_report`), as Tools-Python
/// `bioheaders.gff3.header_report(path, genome)` returns it for the file at
/// `label` (UTF-8; it appears where the reference prints the path). Without
/// a genome, `genome_label` is NULL. Otherwise `genome_label` (UTF-8) is
/// the genome's path as given, `genome_c` its container (FH_C_FASTA,
/// FH_C_FHP_FASTA, FH_C_GFA, FH_C_GFF3, or FH_C_UNSUPPORTED for a name the
/// reference does not read; see `fh_container_for_name`) and `genome` its
/// bytes. A report, a reference raise (FH_HEADER_REPORT_RAISED) and an
/// engine limit (FH_HEADER_REPORT_LIMIT) are FH_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_gff3_header_report(
    e: *const fh_engine,
    label: *const u8,
    label_n: usize,
    data: *const u8,
    n: usize,
    genome_label: *const u8,
    genome_label_n: usize,
    genome_c: i32,
    genome: *const u8,
    genome_n: usize,
    out: *mut *mut fh_header_report,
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
            let label = text_arg(label, label_n, "label")?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let genome = if genome_label.is_null() {
                None
            } else {
                let glabel = text_arg(genome_label, genome_label_n, "genome_label")?;
                let container = if genome_c == FH_C_UNSUPPORTED {
                    None
                } else {
                    Some(sequence_container(genome_c)?)
                };
                let bytes = bytes_in(genome, genome_n).ok_or((
                    FH_E_NULL_ARG,
                    "genome is NULL with nonzero length".to_owned(),
                ))?;
                Some(GenomeInput {
                    label: glabel,
                    container,
                    bytes,
                })
            };
            let report =
                header_report_result(engine.engine.gff3_header_report(label, input, genome))?;
            *out = Box::into_raw(Box::new(report));
            Ok(())
        })
    }
}

/// The container the reference reads a genome path as (ABI 0.4;
/// `header_report::container_for_name`): FH_C_FASTA, FH_C_GFA, FH_C_GFF3, or
/// FH_C_UNSUPPORTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_container_for_name(name: *const u8, n: usize, c: *mut i32) -> fh_rc {
    plain(|| {
        if c.is_null() || name.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(bytes) = (unsafe { bytes_in(name, n) }) else {
            return FH_E_NULL_ARG;
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return FH_E_INVALID_ARGUMENT;
        };
        let value = match container_for_name(text) {
            Some(Container::Fasta) => FH_C_FASTA,
            Some(Container::Gfa) => FH_C_GFA,
            Some(Container::Gff3) => FH_C_GFF3,
            _ => FH_C_UNSUPPORTED,
        };
        unsafe { *c = value };
        FH_OK
    })
}

/// The report status (FH_HEADER_REPORT_OK, _RAISED, _LIMIT; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_status(r: *const fh_header_report) -> i32 {
    plain(
        || match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
            Ok(result) => result.status,
            Err(_) => -1,
        },
    )
}

fn report_of<'a>(r: *const fh_header_report) -> Result<&'a fh_header_report, fh_rc> {
    let result = unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) }?;
    if result.status != FH_HEADER_REPORT_OK {
        return Err(FH_E_RANGE);
    }
    Ok(result)
}

/// `present` (1 or 0); FH_E_RANGE unless FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_present(
    r: *const fh_header_report,
    v: *mut i32,
) -> fh_rc {
    plain(|| {
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        match report_of(r) {
            Ok(x) => {
                unsafe { *v = i32::from(x.present) };
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// `header_type` (borrowed); FH_E_RANGE when the header was not read or
/// unless FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_header_type(
    r: *const fh_header_report,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match report_of(r) {
        Ok(x) => unsafe { out_opt(x.header_type.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// One check (FH_HR_PLACEMENT..FH_HR_GENOME_LINK): its `ok` (FH_HR_OK_*),
/// its message (borrowed) and whether the engine cannot give the check as
/// the reference does (`inexact`, 1 or 0): a message that is the engine's
/// text, or an FH_HR_SCHEMA verdict judged on a header number Python reads
/// as another value (`python-number`), where `ok` itself can differ. A
/// caller that must behave as the reference falls back for any inexact
/// check. FH_E_RANGE unless FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_check(
    r: *const fh_header_report,
    check: i32,
    ok: *mut i32,
    p: *mut *const u8,
    n: *mut usize,
    inexact: *mut i32,
) -> fh_rc {
    plain(|| {
        if ok.is_null() || p.is_null() || n.is_null() || inexact.is_null() {
            return FH_E_NULL_ARG;
        }
        let result = match report_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some((value, message, rough)) = usize::try_from(check)
            .ok()
            .and_then(|i| result.checks.get(i))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe {
            *ok = *value;
            *inexact = i32::from(*rough);
            message.out(p, n);
        }
        FH_OK
    })
}

/// The HDR-009 match (FH_HR_MATCH_*) and its detail (borrowed; empty
/// without a comparison). FH_E_RANGE unless FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_genome(
    r: *const fh_header_report,
    status: *mut i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        if status.is_null() || p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        match report_of(r) {
            Ok(x) => {
                unsafe {
                    *status = x.genome_match;
                    x.genome_detail.out(p, n);
                }
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Number of directive warnings (HDR-010; 0 for an invalid handle or
/// another status).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_warning_count(r: *const fh_header_report) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        report_of(r).map(|x| x.warnings.len()).unwrap_or(0)
    }))
    .unwrap_or(0)
}

/// One directive warning (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_warning_at(
    r: *const fh_header_report,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match report_of(r) {
        Ok(x) => unsafe { out_opt(x.warnings.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// What the reference raises (FH_HR_RAISED_TYPE: the Python exception
/// type, `YAMLError` for any PyYAML class; FH_HR_RAISED_MESSAGE: its text)
/// and whether the text is exactly the reference's (`exact`, 1 or 0; may be
/// NULL). FH_E_RANGE unless FH_HEADER_REPORT_RAISED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_raised(
    r: *const fh_header_report,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
    exact: *mut i32,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(raised) = result.raised.as_ref() else {
            return FH_E_RANGE;
        };
        let Some(text) = usize::try_from(field).ok().and_then(|i| raised.get(i)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe {
            if !exact.is_null() {
                *exact = i32::from(result.raised_exact);
            }
            text.out(p, n);
        }
        FH_OK
    })
}

/// Where the reference raises instead of returning this report
/// (FH_HR_RAISED_TYPE: the Python exception type; FH_HR_RAISED_MESSAGE: its
/// text): a deliberate divergence the engine reports rather than repeats
/// (a truthy non-iterable `derivedFrom`, `TypeError`). FH_E_RANGE when the
/// reference returns this report too, or unless FH_HEADER_REPORT_OK. A
/// caller that must behave as the reference checks this.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_reference_raises(
    r: *const fh_header_report,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let result = match report_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(raised) = result.reference_raises.as_ref() else {
            return FH_E_RANGE;
        };
        let Some(text) = usize::try_from(field).ok().and_then(|i| raised.get(i)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { text.out(p, n) };
        FH_OK
    })
}

/// The limit diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER);
/// FH_E_RANGE unless FH_HEADER_REPORT_LIMIT or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_diag_text(
    r: *const fh_header_report,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = result.diagnostic.as_ref() else {
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// The limit diagnostic's integer fields (FH_DIAG_SEVERITY..; -1 absent);
/// FH_E_RANGE unless FH_HEADER_REPORT_LIMIT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_diag_int(
    r: *const fh_header_report,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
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

/// Release a header report (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_free(r: *mut fh_header_report) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_HEADER_REPORT {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}
