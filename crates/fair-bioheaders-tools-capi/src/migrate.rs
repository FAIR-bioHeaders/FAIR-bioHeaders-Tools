// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Migrate (ABI 0.8).

use super::*;

/// Migrate status (ABI 0.8; contracts/migrate.md M3): valid under the
/// target contract and written (in memory, or to a temporary file that
/// `fh_migrated_commit` renames into place). Exit 0.
pub const FH_MIGRATE_MIGRATED: i32 = 0;
/// Already current: nothing applies (M3.3). Exit 0.
pub const FH_MIGRATE_UNCHANGED: i32 = 1;
/// The working record still violates the target contract (M7). Exit 3.
pub const FH_MIGRATE_NEEDS_INPUT: i32 = 2;
/// The input cannot be migrated as given (M4). Exit 1, or 4 when a
/// `LIMIT.*` diagnostic decided it.
pub const FH_MIGRATE_REFUSED: i32 = 3;

/// Diagnostic lists of an `fh_migrated` (ABI 0.8; M9): `diagnostics[]`
/// (errors: the refusal, or one `MIGRATE.needs-input` per need).
pub const FH_MIGRATE_DIAGNOSTICS: i32 = 0;
/// `warnings[]`: migrate's own and the target check's.
pub const FH_MIGRATE_WARNINGS: i32 = 1;
/// `source_warnings[]`: the warnings the source carried.
pub const FH_MIGRATE_SOURCE_WARNINGS: i32 = 2;

/// A migrate result (ABI 0.8; `Engine::migrate_bytes` or
/// `Engine::migrate_path`). Not thread-safe: `fh_migrated_commit` and
/// `fh_migrated_ledger_json` change it, so use it from one thread at a time.
pub struct fh_migrated {
    tag: u64,
    engine: Engine,
    status: i32,
    output: Option<Bytes>,
    report: Bytes,
    /// `FH_MIGRATE_DIAGNOSTICS`, `_WARNINGS`, `_SOURCE_WARNINGS`.
    lists: [Vec<Diag>; 3],
    entry: Option<LedgerEntry>,
    check_only: bool,
    /// A file result (`fh_engine_migrate_file`): commit applies.
    file: bool,
    /// A file result not yet committed (the pending output, if any).
    pending: Option<PathMigration>,
    /// `fh_migrated_commit` ran (whatever its outcome).
    committed: bool,
    /// `fh_migrated_commit` succeeded: a migrated file is in place.
    committed_ok: bool,
    /// `Migration::refused_by_limit` (exit 4).
    refused_by_limit: bool,
    /// The latest `fh_migrated_ledger_json` document.
    ledger: Option<Bytes>,
}

/// A file written beside its target and renamed into place (ABI 0.8;
/// `AtomicOutput`, contracts/migrate.md M10.6, M13.1). Not thread-safe.
pub struct fh_atomic_output {
    tag: u64,
    engine: Engine,
    /// `None` once committed (or once a commit failed).
    output: Option<AtomicOutput>,
}

/// Test-only fault injection: make the next migrate result's conversion
/// fail as when memory runs out (process-wide; see
/// `tests/fault_injection.rs`).
#[cfg(feature = "fault-injection")]
#[doc(hidden)]
pub fn test_fail_migrated_conversion(fail: bool) {
    FAIL_MIGRATED_CONVERSION.store(fail, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "fault-injection")]
static FAIL_MIGRATED_CONVERSION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// A failed call of the binding layer: its return code and the M9.2 error
/// document (`camelCase`), or its text when it has none or memory for the
/// document cannot be had. A document that fails for another reason is a bug
/// and is reported as one.
fn layer_failure(engine: &Engine, failure: Failure) -> (fh_rc, String) {
    let written = failure
        .document(engine)
        .map(|d| write_for_nul(&d, KeyStyle::Camel));
    match written {
        Some(Ok(text)) => match String::from_utf8(text) {
            Ok(text) => (failure.code, text),
            Err(_) => (failure.code, failure.message),
        },
        Some(Err(f)) if f.code != FH_E_RANGE => (f.code, f.message),
        Some(Err(_)) | None => (failure.code, failure.message),
    }
}

/// [`layer_failure`] of a failed migrate call.
fn migrate_failure(engine: &Engine, e: MigrateError) -> (fh_rc, String) {
    layer_failure(engine, Failure::migrate(e))
}

/// An argument the engine never saw as a value (an unknown container, a
/// path that is empty, holds NUL or, off Unix, is not UTF-8; too many
/// ledger paths): the usage error `bad-options` (M6.5), with its M9.2
/// document.
fn migrate_bad_options(engine: &Engine, message: String) -> (fh_rc, String) {
    layer_failure(engine, Failure::bad_argument(message))
}

/// Host misuse of a handle's state (a second commit, a commit of an
/// in-memory result, a write after a commit, the ledger of a result whose
/// output is not in place): `FH_E_STATE` with plain text, not a document.
/// It says nothing about the input, so it is no M9.2 `error`.
fn migrate_state(message: &str) -> (fh_rc, String) {
    (FH_E_STATE, message.to_owned())
}

/// Memory ran out copying the output, report or ledger for the C caller
/// (M12): the M9.2 document of an out-of-memory error, keeping what the
/// call had read.
fn migrate_conversion_failure(engine: &Engine, m: &Migration, message: &str) -> (fh_rc, String) {
    migrate_failure(engine, MigrateError::out_of_memory_after(message, m))
}

fn migrate_container(engine: &Engine, c: i32) -> Result<Container, (fh_rc, String)> {
    container(c)
        .ok_or_else(|| migrate_bad_options(engine, format!("container {c} is not an FH_C_* value")))
}

/// The options document (M2); none (NULL, 0) is the defaults.
fn migrate_options(engine: &Engine, json: &[u8]) -> Result<MigrateOptions, (fh_rc, String)> {
    options::migrate(engine, json, &mut no_reserve)
        .map(|read| read.options)
        .map_err(|failure| layer_failure(engine, failure))
}

/// `data` as NUL-terminated `Bytes`, moved and grown fallibly: `None` when
/// memory runs out.
fn owned_bytes(mut data: Vec<u8>) -> Option<Bytes> {
    #[cfg(feature = "fault-injection")]
    if FAIL_MIGRATED_CONVERSION.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    data.try_reserve_exact(1).ok()?;
    data.push(0);
    Some(Bytes(data))
}

/// Project a migration for the C caller. `output` is the migrated bytes
/// (in-memory results only).
fn migrated_result(
    engine: &Engine,
    m: &Migration,
    output: Option<Vec<u8>>,
    check_only: bool,
    file: bool,
) -> Result<fh_migrated, (fh_rc, String)> {
    let status = match m.status {
        MigrateStatus::Migrated => FH_MIGRATE_MIGRATED,
        MigrateStatus::Unchanged => FH_MIGRATE_UNCHANGED,
        MigrateStatus::NeedsInput => FH_MIGRATE_NEEDS_INPUT,
        MigrateStatus::Refused => FH_MIGRATE_REFUSED,
        other => {
            return Err(migrate_failure(
                engine,
                MigrateError::from(EngineError::Internal {
                    message: format!(
                        "migrate status {other} has no FH_MIGRATE_* value in this ABI"
                    ),
                }),
            ));
        }
    };
    let output = match output {
        Some(data) => Some(owned_bytes(data).ok_or_else(|| {
            migrate_conversion_failure(
                engine,
                m,
                "memory ran out handing the migrated output to the C caller; use a host with \
                 more memory, or migrate file to file",
            )
        })?),
        None => None,
    };
    let report = match write_for_nul(&MigrationDocument::new(m, engine), KeyStyle::Camel) {
        Ok(text) => owned_bytes(text),
        Err(f) if f.code == FH_E_RANGE => None,
        Err(f) => {
            let internal = EngineError::Internal { message: f.message };
            return Err(migrate_failure(engine, MigrateError::from(internal)));
        }
    }
    .ok_or_else(|| {
        migrate_conversion_failure(
            engine,
            m,
            "memory ran out handing the migrate report to the C caller",
        )
    })?;
    let project = |list: &[Diagnostic]| list.iter().map(project_diag).collect::<Vec<_>>();
    Ok(fh_migrated {
        tag: TAG_MIGRATED,
        engine: engine.clone(),
        status,
        output,
        report,
        lists: [
            project(&m.diagnostics),
            project(&m.warnings),
            project(&m.source_warnings),
        ],
        entry: m.ledger_entry.clone(),
        check_only,
        file,
        pending: None,
        committed: false,
        committed_ok: false,
        refused_by_limit: m.refused_by_limit(),
        ledger: None,
    })
}

/// An optional path argument: NULL (with length 0) is none.
unsafe fn migrate_path_arg(
    engine: &Engine,
    p: *const u8,
    n: usize,
    what: &str,
) -> Result<Option<std::path::PathBuf>, (fh_rc, String)> {
    if p.is_null() {
        if n != 0 {
            return Err((FH_E_NULL_ARG, format!("{what} is NULL with nonzero length")));
        }
        return Ok(None);
    }
    let bytes = unsafe { std::slice::from_raw_parts(p, n) };
    os_path(bytes, what)
        .map(Some)
        .map_err(|(_, message)| migrate_bad_options(engine, message))
}

/// The named paths of one call (M1, M13.1) from the C arguments.
#[allow(clippy::too_many_arguments)]
unsafe fn migrate_paths(
    engine: &Engine,
    in_path: *const u8,
    in_n: usize,
    out_path: *const u8,
    out_n: usize,
    report_path: *const u8,
    report_n: usize,
    ledger_paths: *const *const u8,
    ledger_lens: *const usize,
    ledger_count: usize,
    patch_path: *const u8,
    patch_n: usize,
) -> Result<MigratePaths, (fh_rc, String)> {
    let input = unsafe { migrate_path_arg(engine, in_path, in_n, "in_path")? }
        .ok_or((FH_E_NULL_ARG, "in_path is NULL".to_owned()))?;
    let mut paths = MigratePaths::new(input);
    paths.output = unsafe { migrate_path_arg(engine, out_path, out_n, "out_path")? };
    paths.report = unsafe { migrate_path_arg(engine, report_path, report_n, "report_path")? };
    paths.patch = unsafe { migrate_path_arg(engine, patch_path, patch_n, "patch_path")? };
    if ledger_count > isize::MAX as usize / 8 {
        return Err(migrate_bad_options(
            engine,
            format!("ledger_count {ledger_count} is not a length of two arrays"),
        ));
    }
    if ledger_count > 0 {
        if ledger_paths.is_null() || ledger_lens.is_null() {
            return Err((
                FH_E_NULL_ARG,
                "ledger_paths or ledger_lens is NULL with a nonzero ledger_count".to_owned(),
            ));
        }
        let pointers = unsafe { std::slice::from_raw_parts(ledger_paths, ledger_count) };
        let lengths = unsafe { std::slice::from_raw_parts(ledger_lens, ledger_count) };
        for (i, (&p, &len)) in pointers.iter().zip(lengths).enumerate() {
            let what = format!("ledger path {i}");
            let path = unsafe { migrate_path_arg(engine, p, len, &what)? }
                .ok_or((FH_E_NULL_ARG, format!("{what} is NULL")))?;
            paths.ledgers.push(path);
        }
    }
    Ok(paths)
}

/// Migrate an input held in memory (ABI 0.8; `Engine::migrate_bytes`,
/// contracts/migrate.md M2, M3). `container` is any `FH_C_*` value
/// (`FH_C_AUTO` sniffs a file from its content). A file input may be
/// plain, gzip or BGZF; the output is plain. `options_json` is the M2
/// options document (`snake_case`: `operations`, `edits`, `ledger`,
/// `check_only`, `label`); NULL with length 0 is the defaults. A status
/// (`FH_MIGRATE_*`) is `FH_OK` with a result; for `FH_MIGRATE_MIGRATED`
/// without `check_only`, `fh_migrated_output` holds the migrated bytes.
/// A failed call returns its code and sets `*err`: `FH_E_INVALID_ARGUMENT`
/// for a usage error (M6.5; an unknown container, an unreadable path or an
/// input that is a directory is `bad-options`), `FH_E_IO`, `FH_E_RANGE`
/// when memory runs out where the engine reports it (M12) or for the output
/// or report handed to the C caller, `FH_E_INTERNAL`. `fh_error_message` is
/// then the M9.2 error document in `camelCase`, except that `FH_E_NULL_ARG`,
/// `FH_E_INVALID_HANDLE` and an `FH_E_INTERNAL` from a panic in the C
/// layer itself (outside the engine) are plain text, as in every other
/// call, and so is any error whose document memory cannot be had for (its
/// code is kept). This call never returns `FH_E_STATE`. Engine limits are the engine's
/// options (`fh_options_set_limit`, `fh_options_raise_limit`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_migrate_bytes(
    e: *const fh_engine,
    container: i32,
    input: *const u8,
    n: usize,
    options_json: *const u8,
    options_n: usize,
    out: *mut *mut fh_migrated,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = &engine_of(e)?.engine;
            let input = bytes_in(input, n).ok_or((
                FH_E_NULL_ARG,
                "input is NULL with nonzero length".to_owned(),
            ))?;
            let options_json = bytes_in(options_json, options_n).ok_or((
                FH_E_NULL_ARG,
                "options_json is NULL with nonzero length".to_owned(),
            ))?;
            let container = migrate_container(engine, container)?;
            let options = migrate_options(engine, options_json)?;
            let mut m = engine
                .migrate_bytes(container, input, &options)
                .map_err(|e| migrate_failure(engine, e))?;
            let output = m.output.take();
            let result = migrated_result(engine, &m, output, options.check_only, false)?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

/// Migrate a file (ABI 0.8; `Engine::migrate_path`, contracts/migrate.md
/// M13.1). Paths are OS bytes (UTF-8 off Unix) as pointer plus length; an
/// optional path is NULL with length 0. `in_path` is read twice in bounded
/// memory and never written. `out_path` is NULL exactly when the options
/// set `check_only` (otherwise a usage error, `bad-options`). The report,
/// ledger and patch paths are for the same-file check only: the engine
/// never opens them. `fh_migrate_check_paths` runs first, then the opened
/// input is checked again. For `FH_MIGRATE_MIGRATED` the output is written
/// and synced to a temporary file beside `out_path`; `fh_migrated_commit`
/// renames it into place, and `fh_migrated_free` without a commit deletes
/// it. Errors as `fh_engine_migrate_bytes`; a file that cannot be read or
/// written is `FH_E_IO`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_migrate_file(
    e: *const fh_engine,
    container: i32,
    in_path: *const u8,
    in_n: usize,
    out_path: *const u8,
    out_n: usize,
    report_path: *const u8,
    report_n: usize,
    ledger_paths: *const *const u8,
    ledger_lens: *const usize,
    ledger_count: usize,
    patch_path: *const u8,
    patch_n: usize,
    options_json: *const u8,
    options_n: usize,
    out: *mut *mut fh_migrated,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = &engine_of(e)?.engine;
            let options_json = bytes_in(options_json, options_n).ok_or((
                FH_E_NULL_ARG,
                "options_json is NULL with nonzero length".to_owned(),
            ))?;
            let paths = migrate_paths(
                engine,
                in_path,
                in_n,
                out_path,
                out_n,
                report_path,
                report_n,
                ledger_paths,
                ledger_lens,
                ledger_count,
                patch_path,
                patch_n,
            )?;
            let container = migrate_container(engine, container)?;
            let options = migrate_options(engine, options_json)?;
            let pm = engine
                .migrate_path(container, &paths, &options)
                .map_err(|e| migrate_failure(engine, e))?;
            let mut result =
                migrated_result(engine, &pm.migration, None, options.check_only, true)?;
            result.pending = Some(pm);
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

fn migrated_of<'a>(r: *const fh_migrated) -> Result<&'a fh_migrated, fh_rc> {
    unsafe { handle(r, TAG_MIGRATED, |x| x.tag) }
}

/// The migrate status (`FH_MIGRATE_*`; -1 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_status(r: *const fh_migrated) -> i32 {
    plain(|| migrated_of(r).map_or(-1, |x| x.status))
}

/// Whether a `LIMIT.*` diagnostic decided an `FH_MIGRATE_REFUSED` (exit 4
/// rather than 1; M3, M9.1; `Migration::refused_by_limit`): 1 or 0, -1
/// for an invalid handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_refused_by_limit(r: *const fh_migrated) -> i32 {
    plain(|| migrated_of(r).map_or(-1, |x| i32::from(x.refused_by_limit)))
}

/// The migrated bytes (borrowed): `FH_MIGRATE_MIGRATED` from
/// `fh_engine_migrate_bytes` without `check_only`; FH_E_RANGE otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_output(
    r: *const fh_migrated,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match migrated_of(r) {
        Ok(x) => unsafe { out_opt(x.output.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// The M9 result document (borrowed; `reportVersion` 1.0), with the keys
/// the document defines in `camelCase` (`reportVersion`, `ledgerEntry`,
/// `headerLine`), as `fh_result_json` writes a report. Record content and
/// vocabulary values are never re-cased. Equal to the PyO3 and Wasm
/// documents modulo key style (contracts/migrate.md M9, M14.4).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_report_json(
    r: *const fh_migrated,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match migrated_of(r) {
        Ok(x) => unsafe { out_opt(Some(&x.report), p, n) },
        Err(rc) => rc,
    })
}

/// Number of diagnostics in `list` (`FH_MIGRATE_DIAGNOSTICS`,
/// `FH_MIGRATE_WARNINGS`, `FH_MIGRATE_SOURCE_WARNINGS`; 0 for an invalid
/// handle or list).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_diagnostic_count(r: *const fh_migrated, list: i32) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        migrated_of(r)
            .ok()
            .and_then(|x| usize::try_from(list).ok().and_then(|l| x.lists.get(l)))
            .map_or(0, Vec::len)
    }))
    .unwrap_or(0)
}

fn migrated_diag<'a>(
    r: *const fh_migrated,
    list: i32,
    i: usize,
) -> Result<Option<&'a Diag>, fh_rc> {
    let x = migrated_of(r)?;
    let list = usize::try_from(list)
        .ok()
        .and_then(|l| x.lists.get(l))
        .ok_or(FH_E_INVALID_ARGUMENT)?;
    Ok(list.get(i))
}

/// A diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER) in
/// `list`; FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_diag_text(
    r: *const fh_migrated,
    list: i32,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match migrated_diag(r, list, i) {
        Ok(d) => diag_text_of(d, field, p, n),
        Err(rc) => rc,
    })
}

/// A diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_BYTE_LEN; -1
/// absent) in `list`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_diag_int(
    r: *const fh_migrated,
    list: i32,
    i: usize,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| match migrated_diag(r, list, i) {
        Ok(d) => diag_int_of(d, field, v),
        Err(rc) => rc,
    })
}

/// The ledger (M8) with this result's entry merged (borrowed until the
/// next `fh_migrated_ledger_json` on `r` or `fh_migrated_free`): the
/// `snake_case` ledger document, as every surface writes it. `ledger_in` is
/// the current ledger's text (NULL with length 0, or only white space, is
/// an empty ledger); it is read under the engine's `metadata_bytes` limit
/// and named `ledger_in` in messages. A result without a ledger entry
/// gives `ledger_in` normalised. FH_E_INVALID_ARGUMENT with the M9.2
/// document: a ledger that does not parse (`bad-ledger`), an entry that
/// conflicts with it (`ledger-conflict`, M8.1), and a ledger this engine
/// reads but cannot write back without dropping data (a later minor
/// `ledger_version`, or keys it does not know: `bad-ledger`; M8.3; give a
/// new ledger instead). FH_E_STATE, plain text: a `check_only` result (a
/// check writes no ledger; its would-be entry is in the report only,
/// M8.3), and a migrated file result whose `fh_migrated_commit` has not
/// succeeded (the entry names an output that is not in place). On failure
/// `*p` is NULL and `*n` 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_ledger_json(
    r: *mut fh_migrated,
    ledger_in: *const u8,
    ledger_in_n: usize,
    p: *mut *const u8,
    n: *mut usize,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if p.is_null() || n.is_null() {
                return Err((FH_E_NULL_ARG, "p or n is NULL".to_owned()));
            }
            *p = ptr::null();
            *n = 0;
            let x = handle_mut(r, TAG_MIGRATED, |x| x.tag)
                .map_err(|rc| (rc, "invalid migrate result handle".to_owned()))?;
            let input = bytes_in(ledger_in, ledger_in_n).ok_or((
                FH_E_NULL_ARG,
                "ledger_in is NULL with nonzero length".to_owned(),
            ))?;
            if x.check_only {
                return Err(migrate_state(
                    "a check_only result writes no ledger: its would-be entry is in the report \
                     (ledgerEntry)",
                ));
            }
            if x.file && x.status == FH_MIGRATE_MIGRATED && !x.committed_ok {
                return Err(migrate_state(
                    "the migrated output is not in place: fh_migrated_commit must succeed \
                     before the ledger names it",
                ));
            }
            let fail = |e: MigrateError| migrate_failure(&x.engine, e);
            let mut ledger = Ledger::from_json_with(&x.engine, input, "ledger_in").map_err(fail)?;
            if let Some(entry) = &x.entry {
                ledger.insert(entry.clone()).map_err(fail)?;
            }
            let text = match write_file_for_nul(&ledger.rewrite().map_err(fail)?) {
                Ok(text) => owned_bytes(text),
                Err(f) if f.code == FH_E_RANGE => None,
                Err(f) => return Err(fail(EngineError::Internal { message: f.message }.into())),
            }
            .ok_or_else(|| {
                fail(MigrateError::out_of_memory(
                    "memory ran out handing the ledger to the C caller",
                ))
            })?;
            text.out(p, n);
            x.ledger = Some(text);
            Ok(())
        })
    }
}

/// Rename a file result's output into place (M10.6). A result that is not
/// `FH_MIGRATE_MIGRATED`, or a `check_only` one, has no output: the commit
/// does nothing and returns FH_OK, so a host may always call it. The
/// output target is checked again first: one that has become the input
/// is the usage error `same-file` (FH_E_INVALID_ARGUMENT) and nothing is
/// renamed. A failure deletes the temporary file and leaves the target as
/// it was. A second commit (also after a failed one), and a commit of a
/// result from `fh_engine_migrate_bytes`, is FH_E_STATE with plain text and
/// changes nothing. FH_E_NULL_ARG and FH_E_INVALID_HANDLE are plain text
/// too; every other error carries the M9.2 document.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_commit(r: *mut fh_migrated, err: *mut *mut fh_error) -> fh_rc {
    unsafe {
        guarded(err, || {
            let x = handle_mut(r, TAG_MIGRATED, |x| x.tag)
                .map_err(|rc| (rc, "invalid migrate result handle".to_owned()))?;
            if !x.file {
                return Err(migrate_state(
                    "a result of fh_engine_migrate_bytes has no file to commit",
                ));
            }
            if x.committed {
                return Err(migrate_state(
                    "the result was already committed, or its commit failed",
                ));
            }
            x.committed = true;
            if let Some(pm) = x.pending.take() {
                pm.commit().map_err(|e| migrate_failure(&x.engine, e))?;
            }
            x.committed_ok = true;
            Ok(())
        })
    }
}

/// Release a migrate result (NULL is a no-op). An uncommitted output's
/// temporary file is deleted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_free(r: *mut fh_migrated) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_MIGRATED {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

/// Check the named paths of a call (ABI 0.8; `check_paths`,
/// contracts/migrate.md M13.1), with `fh_engine_migrate_file`'s path
/// arguments: paths that are the same file are the usage error
/// `same-file`, and output, ledger or report targets that are not regular
/// files or new paths are `bad-options` (both FH_E_INVALID_ARGUMENT with
/// the M9.2 document); a link loop is FH_E_IO. Nothing is opened for
/// writing. Hosts call it before anything else and again before each later
/// commit (the ledger, then the report). The engine only gives the error
/// document its provenance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrate_check_paths(
    e: *const fh_engine,
    in_path: *const u8,
    in_n: usize,
    out_path: *const u8,
    out_n: usize,
    report_path: *const u8,
    report_n: usize,
    ledger_paths: *const *const u8,
    ledger_lens: *const usize,
    ledger_count: usize,
    patch_path: *const u8,
    patch_n: usize,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            let engine = &engine_of(e)?.engine;
            let paths = migrate_paths(
                engine,
                in_path,
                in_n,
                out_path,
                out_n,
                report_path,
                report_n,
                ledger_paths,
                ledger_lens,
                ledger_count,
                patch_path,
                patch_n,
            )?;
            check_paths(&paths).map_err(|e| migrate_failure(engine, e))
        })
    }
}

/// Create a temporary file beside `target` (ABI 0.8; `AtomicOutput`,
/// contracts/migrate.md M13.1): symbolic links in `target` are resolved,
/// then `.NAME.fhmigrate-XXXXXX` is created with exclusive create and the
/// target's permission bits. A target that exists and is not a regular
/// file is `bad-options` (FH_E_INVALID_ARGUMENT); a temporary file that
/// cannot be created is FH_E_IO, and nothing is touched. Errors carry the
/// M9.2 document. `fh_atomic_output_free` without a commit deletes the
/// temporary file. Hosts write a report, a ledger or a compressed output
/// through it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_create(
    e: *const fh_engine,
    target: *const u8,
    target_n: usize,
    out: *mut *mut fh_atomic_output,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = &engine_of(e)?.engine;
            let target = migrate_path_arg(engine, target, target_n, "target")?
                .ok_or((FH_E_NULL_ARG, "target is NULL".to_owned()))?;
            let output = AtomicOutput::create(&target).map_err(|e| migrate_failure(engine, e))?;
            *out = Box::into_raw(Box::new(fh_atomic_output {
                tag: TAG_ATOMIC,
                engine: engine.clone(),
                output: Some(output),
            }));
            Ok(())
        })
    }
}

/// Append `n` bytes to the temporary file. FH_E_STATE (plain text) after a
/// commit, or after a failed one. A write that fails (FH_E_IO) may have
/// written a part: a later write or commit is FH_E_STATE with an M9.2 error
/// document, and the target is left as it was.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_write(
    a: *mut fh_atomic_output,
    data: *const u8,
    n: usize,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            let x = handle_mut(a, TAG_ATOMIC, |x| x.tag)
                .map_err(|rc| (rc, "invalid atomic output handle".to_owned()))?;
            let data = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let Some(output) = x.output.as_mut() else {
                return Err(migrate_state(
                    "the atomic output was already committed, or its commit failed",
                ));
            };
            output
                .write_all(data)
                .map_err(|e| migrate_failure(&x.engine, e))
        })
    }
}

/// Flush and sync the file, rename it over the target, then sync the
/// directory (Unix). A failure deletes the temporary file and leaves the
/// target as it was. A second commit (also after a failed one) is
/// FH_E_STATE (plain text) and changes nothing. A commit after a failed
/// write is FH_E_STATE too, with an M9.2 error document, and also deletes
/// the temporary file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_commit(
    a: *mut fh_atomic_output,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            let x = handle_mut(a, TAG_ATOMIC, |x| x.tag)
                .map_err(|rc| (rc, "invalid atomic output handle".to_owned()))?;
            let Some(output) = x.output.take() else {
                return Err(migrate_state(
                    "the atomic output was already committed, or its commit failed",
                ));
            };
            output.commit().map_err(|e| migrate_failure(&x.engine, e))
        })
    }
}

/// Release an atomic output (NULL is a no-op); without a commit its
/// temporary file is deleted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_free(a: *mut fh_atomic_output) {
    let _ = plain(|| {
        if !a.is_null() && unsafe { (*a).tag } == TAG_ATOMIC {
            mark_dead(unsafe { &mut (*a).tag });
            drop(unsafe { Box::from_raw(a) });
        }
        FH_OK
    });
}
