// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Parent links (ABI 0.2).

use super::*;

/// One parent added to a set: the label is copied, the data borrowed.
pub(crate) struct ParentSlot {
    pub(crate) label: String,
    pub(crate) container: Container,
    data: *const u8,
    len: usize,
    /// A file slot (ABI 0.6): read from this path, in chunks, by each call
    /// that reads the set; `data` and `len` are then unused.
    path: Option<std::path::PathBuf>,
}

impl ParentSlot {
    /// Where the slot's bytes come from.
    pub(crate) fn source(&self) -> InputSource<'_> {
        match &self.path {
            Some(path) => InputSource::Path(path),
            // Checked non-NULL for nonzero lengths when added.
            None => InputSource::Bytes(unsafe { bytes_in(self.data, self.len) }.unwrap_or(&[])),
        }
    }
}

/// Parents (or genomes) under construction for an
/// `fh_engine_verify_parent_links` call (ABI 0.2) or an
/// `fh_engine_genome_reference_result` call (ABI 0.5). Labels are copied;
/// data stays borrowed from the caller until the last call that reads the
/// set returns. Like `fh_options`, a set is not thread-safe:
/// do not add to it from two threads, or while a call reads it.
pub struct fh_parent_set {
    pub(crate) tag: u64,
    pub(crate) parents: Vec<ParentSlot>,
}

/// One claim, projected.
struct PlClaim {
    verdict: i32,
    reason: i32,
    index: usize,
    texts: [Option<Bytes>; 3],
    parents: Vec<usize>,
}

/// One parent row, projected.
struct PlParent {
    disposition: i32,
    label: Bytes,
    unchecked: Option<[Bytes; 2]>,
    result: Box<fh_result>,
    reference: PlReference,
}

/// The reference reader's view of one parent, projected.
struct PlReference {
    status: i32,
    /// 0 checksum, 1 header type, 2 reason, 3 Python type, 4 message, 5
    /// limit code, 6 metadata JSON.
    texts: [Option<Bytes>; 7],
    exact: Option<bool>,
}

fn project_reference(view: &ReferenceParent) -> Result<PlReference, (fh_rc, String)> {
    let mut texts: [Option<Bytes>; 7] = Default::default();
    let (status, exact) = match view {
        ReferenceParent::Read {
            checksum,
            header_type,
            metadata,
        } => {
            texts[0] = Some(Bytes::of(checksum));
            texts[1] = header_type.as_deref().map(Bytes::of);
            texts[6] = Some(document_bytes(metadata, KeyStyle::Snake)?);
            (FH_PARENT_REFERENCE_READ, None)
        }
        ReferenceParent::Unread {
            reason,
            reason_exact,
        } => {
            texts[2] = Some(Bytes::of(reason));
            (FH_PARENT_REFERENCE_UNREAD, Some(*reason_exact))
        }
        ReferenceParent::Raised {
            python_type,
            message,
            message_exact,
        } => {
            texts[3] = Some(Bytes::of(python_type));
            texts[4] = Some(Bytes::of(message));
            (FH_PARENT_REFERENCE_RAISED, Some(*message_exact))
        }
        ReferenceParent::Limit(d) => {
            texts[4] = Some(Bytes::of(&d.message));
            texts[5] = Some(Bytes::of(d.code));
            (FH_PARENT_REFERENCE_LIMIT, None)
        }
    };
    Ok(PlReference {
        status,
        texts,
        exact,
    })
}

/// A parent-link result (ABI 0.2). It owns copies of everything it exposes,
/// including the target's and each parent's `fh_result`.
pub struct fh_parentlinks {
    tag: u64,
    status: i32,
    target: Box<fh_result>,
    claims: Vec<PlClaim>,
    parents: Vec<PlParent>,
    diagnostics: Vec<Diag>,
    notices: Vec<Bytes>,
    json: Bytes,
}

/// New, empty parent set.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_new(out: *mut *mut fh_parent_set) -> fh_rc {
    plain(|| {
        if out.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe {
            *out = Box::into_raw(Box::new(fh_parent_set {
                tag: TAG_PARENT_SET,
                parents: Vec::new(),
            }))
        };
        FH_OK
    })
}

/// Add a parent. `label` (UTF-8, copied) is display text; the parent's
/// identity is its 0-based index (written to `index_out` when not NULL).
/// `data` is BORROWED until the last `fh_engine_verify_parent_links` or
/// `fh_engine_genome_reference_result` call reading the set returns. The
/// label-length and parent-count limits are the engine's and are checked by
/// those calls; invalid UTF-8 is FH_E_INVALID_ARGUMENT here.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_add(
    s: *mut fh_parent_set,
    label: *const u8,
    label_n: usize,
    c: i32,
    data: *const u8,
    n: usize,
    index_out: *mut usize,
) -> fh_rc {
    plain(|| {
        let set = match unsafe { handle_mut(s, TAG_PARENT_SET, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(label) = (unsafe { bytes_in(label, label_n) }) else {
            return FH_E_NULL_ARG;
        };
        let Ok(label) = std::str::from_utf8(label) else {
            return FH_E_INVALID_ARGUMENT;
        };
        let Some(container) = container(c) else {
            return FH_E_INVALID_ARGUMENT;
        };
        if n > 0 && data.is_null() {
            return FH_E_NULL_ARG;
        }
        if !index_out.is_null() {
            unsafe { *index_out = set.parents.len() };
        }
        set.parents.push(ParentSlot {
            label: label.to_owned(),
            container,
            data,
            len: n,
            path: None,
        });
        FH_OK
    })
}

/// Add a parent read from a file (ABI 0.6). `label` is as for
/// `fh_parent_set_add` (display text: it need not be the path). `path` is
/// copied: OS bytes on Unix, UTF-8 elsewhere; empty, containing NUL or (off
/// Unix) not UTF-8 is FH_E_INVALID_ARGUMENT. The file is not opened here:
/// each `fh_engine_verify_parent_links`, `fh_engine_verify_parent_links_file`
/// or `fh_engine_genome_reference_result` call reading the set opens it and
/// reads it to its end in chunks, never holding it whole, and the result is
/// the one its bytes give through `fh_parent_set_add`. The path must name a
/// regular file: anything else (a directory, FIFO, device or socket) fails
/// that call with FH_E_INVALID_ARGUMENT without being read, so a call never
/// blocks on a pipe or reads a device forever. A file that cannot be opened
/// or read fails it with FH_E_IO. `fh_engine_verify_parent_links` and
/// `fh_engine_verify_parent_links_file` open every file of the call before
/// reading any.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_add_file(
    s: *mut fh_parent_set,
    label: *const u8,
    label_n: usize,
    c: i32,
    path: *const u8,
    path_n: usize,
    index_out: *mut usize,
) -> fh_rc {
    plain(|| {
        let set = match unsafe { handle_mut(s, TAG_PARENT_SET, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(label) = (unsafe { bytes_in(label, label_n) }) else {
            return FH_E_NULL_ARG;
        };
        let Ok(label) = std::str::from_utf8(label) else {
            return FH_E_INVALID_ARGUMENT;
        };
        let Some(container) = container(c) else {
            return FH_E_INVALID_ARGUMENT;
        };
        let path = match unsafe { path_arg(path, path_n, "path") } {
            Ok(path) => path,
            Err((rc, _)) => return rc,
        };
        if !index_out.is_null() {
            unsafe { *index_out = set.parents.len() };
        }
        set.parents.push(ParentSlot {
            label: label.to_owned(),
            container,
            data: ptr::null(),
            len: 0,
            path: Some(path),
        });
        FH_OK
    })
}

/// Release a parent set (NULL is a no-op). Results never borrow from it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_free(s: *mut fh_parent_set) {
    let _ = plain(|| {
        if !s.is_null() && unsafe { (*s).tag } == TAG_PARENT_SET {
            mark_dead(unsafe { &mut (*s).tag });
            drop(unsafe { Box::from_raw(s) });
        }
        FH_OK
    });
}

fn borrowed(mut result: fh_result) -> Box<fh_result> {
    result.owned = false;
    Box::new(result)
}

fn verdict_codes(verdict: &ClaimVerdict) -> (i32, i32, Vec<usize>) {
    match verdict {
        ClaimVerdict::CheckedPass { parents } => (FH_CLAIM_CHECKED_PASS, -1, parents.clone()),
        ClaimVerdict::CheckedFail { compared } => (FH_CLAIM_CHECKED_FAIL, -1, compared.clone()),
        ClaimVerdict::NotChecked { reason } => match reason {
            NotCheckedReason::NoSuppliedParentOfType { .. } => (
                FH_CLAIM_NOT_CHECKED,
                FH_NC_NO_SUPPLIED_PARENT_OF_TYPE,
                Vec::new(),
            ),
            NotCheckedReason::NoReadableParentOfType { unreadable, .. } => (
                FH_CLAIM_NOT_CHECKED,
                FH_NC_NO_READABLE_PARENT_OF_TYPE,
                unreadable.clone(),
            ),
            NotCheckedReason::IncompleteClaim => {
                (FH_CLAIM_NOT_CHECKED, FH_NC_INCOMPLETE_CLAIM, Vec::new())
            }
        },
    }
}

fn disposition_code(d: &ParentDisposition) -> i32 {
    match d {
        ParentDisposition::RecordedMatch => FH_PARENT_RECORDED_MATCH,
        ParentDisposition::NotRecorded => FH_PARENT_NOT_RECORDED,
        ParentDisposition::Unchecked { .. } => FH_PARENT_UNCHECKED,
        ParentDisposition::ComparedNoMatch => FH_PARENT_COMPARED_NO_MATCH,
    }
}

fn project_parentlinks(report: ParentLinkReport) -> Result<fh_parentlinks, (fh_rc, String)> {
    let json = document_bytes(&ParentLinksView(&report), KeyStyle::Snake)?;
    let status = match report.status {
        ParentLinkStatus::Pass => FH_PL_PASS,
        ParentLinkStatus::Fail => FH_PL_FAIL,
        ParentLinkStatus::NotRun => FH_PL_NOT_RUN,
    };
    let claims = report
        .claims
        .iter()
        .map(|c| {
            let (verdict, reason, parents) = verdict_codes(&c.verdict);
            let text = |t: &str| (!t.is_empty()).then(|| Bytes::of(t));
            PlClaim {
                verdict,
                reason,
                index: c.index,
                texts: [
                    text(&c.header_type),
                    text(&c.checksum),
                    c.relationship.as_deref().map(Bytes::of),
                ],
                parents,
            }
        })
        .collect();
    let diagnostics = report
        .diagnostics
        .iter()
        .zip(&report.diagnostic_parents)
        .map(|(d, parent)| {
            let mut diag = project_diag(d);
            diag.parent = parent.map_or(-1, |p| p as i64);
            diag
        })
        .collect();
    let notices = report.notices.iter().map(|n| Bytes::of(n)).collect();
    let parents = report
        .parents
        .into_iter()
        .map(|row| {
            Ok(PlParent {
                disposition: disposition_code(&row.disposition),
                label: Bytes::of(&row.label),
                unchecked: match &row.disposition {
                    ParentDisposition::Unchecked { code, message } => {
                        Some([Bytes::of(code), Bytes::of(message)])
                    }
                    _ => None,
                },
                reference: project_reference(&row.reference)?,
                result: borrowed(project(row.report)?),
            })
        })
        .collect::<Result<_, (fh_rc, String)>>()?;
    Ok(fh_parentlinks {
        tag: TAG_PARENT_LINKS,
        status,
        target: borrowed(project(report.target_report)?),
        claims,
        parents,
        diagnostics,
        notices,
        json,
    })
}

/// Verify the target's `derivedFrom` claims against the parents (rule C3,
/// ABI 0.2). `parents` may be NULL for no parents. `flags` is 0 or
/// FH_PL_REQUIRE_ALL. More parents than FH_LIMIT_PARENT_LINK_PARENTS or a
/// label over FH_LIMIT_PARENT_LINK_LABEL_BYTES is FH_E_INVALID_ARGUMENT and
/// no result. The result owns everything it exposes: the set and every
/// input buffer may be released as soon as this returns. File slots
/// (`fh_parent_set_add_file`, ABI 0.6) are read during the call; one that
/// is not a regular file is FH_E_INVALID_ARGUMENT, and one that cannot be
/// opened or read FH_E_IO, with no result.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_verify_parent_links(
    e: *const fh_engine,
    target_c: i32,
    target: *const u8,
    target_n: usize,
    parents: *const fh_parent_set,
    flags: u32,
    out: *mut *mut fh_parentlinks,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            parent_links(
                e,
                target_c,
                RawTarget::Bytes(target, target_n),
                parents,
                flags,
                out,
            )
        })
    }
}

/// `fh_engine_verify_parent_links` with the target read from a file (ABI
/// 0.6): `path` is OS bytes on Unix, UTF-8 elsewhere (empty, containing NUL
/// or not UTF-8 off Unix is FH_E_INVALID_ARGUMENT). The target is read to its
/// end in chunks, never held whole, and the result is the one its bytes give
/// as a buffer. The target, like a file slot, must be a regular file
/// (otherwise FH_E_INVALID_ARGUMENT, unread). A target or file slot that
/// cannot be opened or read is FH_E_IO and no result. Arguments are checked
/// in `fh_engine_verify_parent_links`'s order: `out`, the engine, the
/// container, then the path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_verify_parent_links_file(
    e: *const fh_engine,
    target_c: i32,
    path: *const u8,
    path_n: usize,
    parents: *const fh_parent_set,
    flags: u32,
    out: *mut *mut fh_parentlinks,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            parent_links(
                e,
                target_c,
                RawTarget::Path(path, path_n),
                parents,
                flags,
                out,
            )
        })
    }
}

/// The target argument of `fh_engine_verify_parent_links` (a buffer) or
/// `fh_engine_verify_parent_links_file` (a path), checked in ABI 0.5's
/// order: after `out`, the engine and the container.
enum RawTarget {
    Bytes(*const u8, usize),
    Path(*const u8, usize),
}

/// The body of `fh_engine_verify_parent_links` and
/// `fh_engine_verify_parent_links_file`.
unsafe fn parent_links(
    e: *const fh_engine,
    target_c: i32,
    target: RawTarget,
    parents: *const fh_parent_set,
    flags: u32,
    out: *mut *mut fh_parentlinks,
) -> Result<(), (fh_rc, String)> {
    unsafe {
        if out.is_null() {
            return Err((FH_E_NULL_ARG, "out is NULL".into()));
        }
        *out = ptr::null_mut();
        let engine = handle(e, TAG_ENGINE, |x| x.tag)
            .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
        let target_container = container(target_c)
            .ok_or((FH_E_INVALID_ARGUMENT, "unknown target container".to_owned()))?;
        let target_path;
        let target = match target {
            RawTarget::Bytes(p, n) => InputSource::Bytes(bytes_in(p, n).ok_or((
                FH_E_NULL_ARG,
                "target is NULL with nonzero length".to_owned(),
            ))?),
            RawTarget::Path(p, n) => {
                target_path = path_arg(p, n, "path")?;
                InputSource::Path(&target_path)
            }
        };
        if flags & !FH_PL_REQUIRE_ALL != 0 {
            return Err((FH_E_INVALID_ARGUMENT, format!("unknown flags {flags:#x}")));
        }
        let slots: &[ParentSlot] = if parents.is_null() {
            &[]
        } else {
            &handle(parents, TAG_PARENT_SET, |x| x.tag)
                .map_err(|rc| (rc, "invalid parent set handle".to_owned()))?
                .parents
        };
        let inputs: Vec<ParentSource<'_>> = slots
            .iter()
            .map(|slot| ParentSource {
                label: &slot.label,
                container: slot.container,
                source: slot.source(),
            })
            .collect();
        let opts = ParentLinkOptions {
            require_all: flags & FH_PL_REQUIRE_ALL != 0,
            target_container,
        };
        let report = engine
            .engine
            .verify_parent_links_sources(target, &inputs, &opts)
            .map_err(|e| (engine_code(&e), e.to_string()))?;
        *out = Box::into_raw(Box::new(project_parentlinks(report)?));
        Ok(())
    }
}

unsafe fn links<'a>(r: *const fh_parentlinks) -> Result<&'a fh_parentlinks, fh_rc> {
    unsafe { handle(r, TAG_PARENT_LINKS, |x| x.tag) }
}

/// The aggregate status (0 pass, 1 fail, 2 not run; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_status(r: *const fh_parentlinks) -> i32 {
    plain(|| match unsafe { links(r) } {
        Ok(x) => x.status,
        Err(_) => -1,
    })
}

/// The target's own read result (borrowed: it dies with `r` when
/// `fh_parentlinks_free` runs; do not free it).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_target(
    r: *const fh_parentlinks,
    target: *mut *const fh_result,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if target.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe { *target = &*x.target };
        FH_OK
    })
}

/// Number of claims (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.claims.len())
    }))
    .unwrap_or(0)
}

/// One claim: verdict, not-checked reason (-1 unless FH_CLAIM_NOT_CHECKED)
/// and position in `derivedFrom`. Each output may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim(
    r: *const fh_parentlinks,
    i: usize,
    verdict: *mut i32,
    not_checked_reason: *mut i32,
    derived_from_index: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(c) = x.claims.get(i) else {
            return FH_E_RANGE;
        };
        unsafe {
            if !verdict.is_null() {
                *verdict = c.verdict;
            }
            if !not_checked_reason.is_null() {
                *not_checked_reason = c.reason;
            }
            if !derived_from_index.is_null() {
                *derived_from_index = c.index;
            }
        }
        FH_OK
    })
}

/// A claim's text (0 header type, 1 checksum, 2 relationship); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_text(
    r: *const fh_parentlinks,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(c) = x.claims.get(i) else {
            return FH_E_RANGE;
        };
        let Some(slot) = usize::try_from(field).ok().and_then(|f| c.texts.get(f)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { out_opt(slot.as_ref(), p, n) }
    })
}

/// Number of parent indices a claim names (matched, compared or unreadable).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_parent_count(
    r: *const fh_parentlinks,
    i: usize,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(c) = x.claims.get(i) else {
            return FH_E_RANGE;
        };
        unsafe { *n = c.parents.len() };
        FH_OK
    })
}

/// The j-th parent index a claim names (0-based, call order).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_parent_at(
    r: *const fh_parentlinks,
    i: usize,
    j: usize,
    parent_index: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if parent_index.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(idx) = x.claims.get(i).and_then(|c| c.parents.get(j)) else {
            return FH_E_RANGE;
        };
        unsafe { *parent_index = *idx };
        FH_OK
    })
}

/// Number of parents (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.parents.len())
    }))
    .unwrap_or(0)
}

/// A parent's disposition (0 recorded match, 1 not recorded, 2 unchecked, 3 compared no match).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent(
    r: *const fh_parentlinks,
    j: usize,
    disposition: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if disposition.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { *disposition = row.disposition };
        FH_OK
    })
}

/// A parent's label, verbatim (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_label(
    r: *const fh_parentlinks,
    j: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { out_opt(Some(&row.label), p, n) }
    })
}

/// An unchecked parent's first-error code (0) or message (1); FH_E_RANGE for other dispositions.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_unchecked(
    r: *const fh_parentlinks,
    j: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        if !(0..=1).contains(&field) {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(row.unchecked.as_ref().map(|t| &t[field as usize]), p, n) }
    })
}

/// A parent's own read result (borrowed: it dies with `r` when
/// `fh_parentlinks_free` runs; do not free it). Parent validity is separate
/// from the C3 status, which never folds it in.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_result(
    r: *const fh_parentlinks,
    j: usize,
    res: *mut *const fh_result,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if res.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { *res = &*row.result };
        FH_OK
    })
}

/// How the reference reader (Tools-Python `cli._parent`) reads a parent
/// (ABI 0.5): it computes a checksum (`fh_parentlinks_parent_reference_text`
/// fields 0, 1 and 6).
pub const FH_PARENT_REFERENCE_READ: i32 = 0;
/// It computes no checksum, for a reason (field 2;
/// `fh_parentlinks_parent_reference_exact` says whether the reason is its
/// text exactly).
pub const FH_PARENT_REFERENCE_UNREAD: i32 = 1;
/// It raises (fields 3 and 4; `fh_parentlinks_parent_reference_exact`).
pub const FH_PARENT_REFERENCE_RAISED: i32 = 2;
/// An engine limit refused the parent; the reference has none (fields 4
/// and 5).
pub const FH_PARENT_REFERENCE_LIMIT: i32 = 3;

/// The reference reader's view of parent `j` (ABI 0.5): FH_PARENT_REFERENCE_*
/// in `status`. It is read from the same scan as the row's own result, so
/// the parent's bytes are read once. The reference types a file by its
/// name; the view types it by the container the parent was given (for
/// FH_CONTAINER_AUTO, the sniffed one). It can differ from the disposition:
/// the reference refuses some headers this engine reads (a NaN or infinity,
/// a non-string key, an integer over Python's 4,300-digit limit, a line
/// with U+0085, U+2028 or U+2029, invalid UTF-8).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_reference(
    r: *const fh_parentlinks,
    j: usize,
    status: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if status.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { *status = row.reference.status };
        FH_OK
    })
}

/// A field of parent `j`'s reference view (ABI 0.5; borrowed): 0 checksum
/// and 1 header type (READ; header type absent when the reference leaves
/// it `None`), 2 reason (UNREAD), 3 Python exception type (RAISED), 4
/// message (RAISED, or the LIMIT diagnostic's), 5 limit diagnostic code
/// (LIMIT), 6 the header metadata as JSON text (READ). FH_E_RANGE for a
/// field the view does not have; FH_E_INVALID_ARGUMENT for another field.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_reference_text(
    r: *const fh_parentlinks,
    j: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        if !(0..=6).contains(&field) {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(row.reference.texts[field as usize].as_ref(), p, n) }
    })
}

/// Whether parent `j`'s reference view text (an UNREAD reason or a RAISED
/// message) is exactly the reference's (1) or the engine's own (0); ABI
/// 0.5. When it is 0 the status itself may differ too (the reference can
/// read, or report another reason, where the view raises), so a caller
/// that must behave as the reference falls back for any inexact view.
/// FH_E_RANGE for a READ or LIMIT view.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_reference_exact(
    r: *const fh_parentlinks,
    j: usize,
    exact: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if exact.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        match row.reference.exact {
            Some(e) => {
                unsafe { *exact = i32::from(e) };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}

/// Number of parent-link diagnostics (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_diagnostic_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.diagnostics.len())
    }))
    .unwrap_or(0)
}

/// A parent-link diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_diag_text(
    r: *const fh_parentlinks,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(d) = x.diagnostics.get(i) else {
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// A parent-link diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_PARENT_INDEX; -1 absent).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_diag_int(
    r: *const fh_parentlinks,
    i: usize,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = x.diagnostics.get(i) else {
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

/// Number of identity notices (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_notice_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.notices.len())
    }))
    .unwrap_or(0)
}

/// One identity notice (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_notice_at(
    r: *const fh_parentlinks,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(b) = x.notices.get(i) else {
            return FH_E_RANGE;
        };
        unsafe { out_opt(Some(b), p, n) }
    })
}

/// Derived JSON view (logging and differentials only).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_json(
    r: *const fh_parentlinks,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(Some(&x.json), p, n) }
    })
}

/// Release a parent-link result and the results it owns (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_free(r: *mut fh_parentlinks) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_PARENT_LINKS {
            mark_dead(unsafe { &mut (*r).tag });
            let mut owned = unsafe { Box::from_raw(r) };
            mark_dead(&mut owned.target.tag);
            for row in &mut owned.parents {
                mark_dead(&mut row.result.tag);
            }
            drop(owned);
        }
        FH_OK
    });
}
