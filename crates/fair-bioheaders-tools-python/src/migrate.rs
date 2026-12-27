// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Migrate (specs/020 P11, T061; contracts/migrate.md M13.2): the PyO3
//! side of `Engine.migrate`, `Engine.migrate_path`, `Engine.ledger_merge`,
//! `migrate_check_paths` and `AtomicOutput`. The binding copies the C ABI's
//! choices (crates/fair-bioheaders-tools-capi README "Migrate (ABI 0.8)"):
//!
//! - a usage error (M6.5) is `MigrateUsageError`, a `ValueError`, with
//!   `code`, `pointer` and `document` (the M9.2 error document,
//!   `snake_case`). An argument the engine never sees as a value (an
//!   unknown container, a path that is empty or holds NUL) is `bad-options`
//!   with a null pointer (T054a item 29);
//! - out of memory (M12) is `MemoryError`, I/O an `OSError` (the errno's
//!   subclass, with the path), an engine state, cancellation or internal
//!   failure the engine's usual exception; each carries `document` too;
//! - host misuse of a handle's state (a second commit, a commit or write
//!   after `close`, a write after a commit, the ledger of a `check_only`
//!   result or of a migrated file result before a successful commit) is
//!   `RuntimeError` with plain text and no document: it says nothing about
//!   the input, and M9.2's `error.kind` has no value for it.
//!
//! Engine work (reading, migrating, writing, committing) runs with the
//! interpreter detached. Converting arguments and building the Python
//! report, output and error objects hold it.

use crate::{MigrateUsageError, owned, py_bytes, py_decimal, py_int, py_text, to_py_err};
use fair_bioheaders_tools::EngineError;
use fair_bioheaders_tools::binding::document::{
    KeyStyle, MigrationDocument, Sink, Walk, write, write_file,
};
use fair_bioheaders_tools::binding::failure::{Failure, code};
use fair_bioheaders_tools::binding::options::migrate_part;
use fair_bioheaders_tools::binding::room::no_reserve;
use fair_bioheaders_tools::migrate::{
    AtomicOutput, Ledger, LedgerEntry, MigrateError, MigrateOptions, MigratePaths, Migration,
    PathMigration,
};
use fair_bioheaders_tools::{Container, Engine};
use pyo3::exceptions::{PyMemoryError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList, PyString, PyTuple};
use std::path::PathBuf;
use std::sync::Mutex;

/// An engine document as Python objects, built from its walker's events (no
/// tree or text between): numbers are `int` (exact, any size) or, for a
/// decimal, `float` or, with `exact_decimals`, `decimal.Decimal` (as every
/// other result converts them). A Python allocation that fails raises
/// `MemoryError`.
pub(crate) fn document_to_py<'py>(
    py: Python<'py>,
    document: &impl Walk,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let mut builder = PyBuilder {
        py,
        exact_decimals,
        open: Vec::new(),
        done: None,
    };
    document.walk(&mut builder)?;
    builder
        .done
        .ok_or_else(|| crate::InternalError::new_err("internal error: an empty document"))
}

/// The [`Sink`] of [`document_to_py`].
struct PyBuilder<'py> {
    py: Python<'py>,
    exact_decimals: bool,
    /// The containers begun and not ended, outermost first.
    open: Vec<Open<'py>>,
    /// The finished document.
    done: Option<Bound<'py, PyAny>>,
}

enum Open<'py> {
    List(Bound<'py, PyList>),
    /// With the key the next value belongs to.
    Dict(Bound<'py, PyDict>, Option<Bound<'py, PyAny>>),
}

impl<'py> PyBuilder<'py> {
    fn put(&mut self, value: Bound<'py, PyAny>) -> PyResult<()> {
        match self.open.last_mut() {
            None => self.done = Some(value),
            Some(Open::List(list)) => list.append(value)?,
            Some(Open::Dict(dict, key)) => match key.take() {
                Some(key) => dict.set_item(key, value)?,
                None => return Err(unbalanced()),
            },
        }
        Ok(())
    }

    fn end(&mut self) -> PyResult<()> {
        let value = match self.open.pop() {
            Some(Open::List(list)) => list.into_any(),
            Some(Open::Dict(dict, None)) => dict.into_any(),
            Some(Open::Dict(_, Some(_))) | None => return Err(unbalanced()),
        };
        self.put(value)
    }
}

/// A walker's events do not nest (a bug).
fn unbalanced() -> PyErr {
    crate::InternalError::new_err("internal error: a document's events do not nest")
}

impl Sink for PyBuilder<'_> {
    type Error = PyErr;

    fn begin_object(&mut self) -> PyResult<()> {
        // SAFETY: a new reference, or NULL with a Python error set.
        let dict = owned(self.py, unsafe { pyo3::ffi::PyDict_New() })?;
        self.open.push(Open::Dict(dict.cast_into()?, None));
        Ok(())
    }

    /// The PyO3 key style is the engine's own, `snake_case`.
    fn key(&mut self, key: &str) -> PyResult<()> {
        self.content_key(key)
    }

    fn content_key(&mut self, key: &str) -> PyResult<()> {
        let text = py_text(self.py, key)?;
        match self.open.last_mut() {
            Some(Open::Dict(_, slot @ None)) => *slot = Some(text),
            _ => return Err(unbalanced()),
        }
        Ok(())
    }

    fn end_object(&mut self) -> PyResult<()> {
        self.end()
    }

    fn begin_array(&mut self) -> PyResult<()> {
        // SAFETY: as in `begin_object`.
        let list = owned(self.py, unsafe { pyo3::ffi::PyList_New(0) })?;
        self.open.push(Open::List(list.cast_into()?));
        Ok(())
    }

    fn end_array(&mut self) -> PyResult<()> {
        self.end()
    }

    fn string(&mut self, text: &str) -> PyResult<()> {
        let text = py_text(self.py, text)?;
        self.put(text)
    }

    fn number_text(&mut self, text: &str) -> PyResult<()> {
        let number = number_to_py(self.py, text, self.exact_decimals)?;
        self.put(number)
    }

    fn bool(&mut self, value: bool) -> PyResult<()> {
        let value = value.into_pyobject(self.py)?.to_owned().into_any();
        self.put(value)
    }

    fn null(&mut self) -> PyResult<()> {
        self.put(self.py.None().into_bound(self.py))
    }
}

/// A number's JSON text (the engine's exact text, `arbitrary_precision`).
/// An integer is exact; a decimal is the nearest `float` (`1e-400` is
/// `0.0`) unless `exact_decimals`. `report_json` keeps the engine's text
/// unchanged.
fn number_to_py<'py>(
    py: Python<'py>,
    text: &str,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let text = text.to_ascii_lowercase();
    if !text.contains(['.', 'e']) {
        if let Ok(i) = text.parse::<i64>() {
            return Ok(i.into_pyobject(py)?.into_any());
        }
        // Beyond i64: from the exact value's bytes, never int(str) or
        // int(Decimal), which Python's integer string-conversion digit
        // limit bounds (int(Decimal) too under the pure-Python _pydecimal).
        let exact = fair_bioheaders_tools::Number::parse_int(&text).map_err(|_| {
            pyo3::exceptions::PyValueError::new_err(format!("not a JSON number: {text:.40}"))
        })?;
        return py_int(py, &exact);
    }
    if exact_decimals {
        return py_decimal(py, &text);
    }
    let f: f64 = text.parse().map_err(|_| {
        pyo3::exceptions::PyValueError::new_err(format!("not a JSON number: {text:.40}"))
    })?;
    Ok(f.into_pyobject(py)?.into_any())
}

/// A failed migrate call as the Python exception (module docs). Every
/// exception but host misuse carries `document`, the M9.2 error document.
pub(crate) fn failure_err(
    py: Python<'_>,
    engine: &Engine,
    failure: Failure,
    exact_decimals: bool,
) -> PyErr {
    let Some(error) = &failure.error else {
        return crate::failure_to_py(failure);
    };
    let err = match (&**error, failure.reason) {
        // `OSError` takes the errno and the path from the engine's error.
        (MigrateError::Engine { error, .. }, _) => to_py_err(error.clone()),
        (MigrateError::Usage { pointer, .. }, Some(reason)) => {
            let err = MigrateUsageError::new_err(failure.message.clone());
            let value = err.value(py);
            // Attributes on a fresh exception instance only fail when
            // memory runs out; the exception is raised either way.
            let _ = value.setattr("code", reason);
            let _ = value.setattr("pointer", pointer.as_deref());
            err
        }
        _ => crate::failure_to_py(Failure::new(failure.code, failure.message.clone())),
    };
    let Some(document) = failure.document(engine) else {
        return err;
    };
    match document_to_py(py, &document, exact_decimals) {
        Ok(document) => {
            let _ = err.value(py).setattr("document", document);
            err
        }
        // The document could not be built (memory): raise that instead.
        Err(conversion) => conversion,
    }
}

/// [`failure_err`] of an engine call.
pub(crate) fn migrate_err(
    py: Python<'_>,
    engine: &Engine,
    e: MigrateError,
    exact_decimals: bool,
) -> PyErr {
    failure_err(py, engine, Failure::migrate(e), exact_decimals)
}

/// Host misuse of a handle's state: `RuntimeError`, plain text (T054a
/// item 29; the C ABI's `FH_E_STATE`).
fn misuse(message: &str) -> PyErr {
    PyRuntimeError::new_err(message.to_owned())
}

/// A container by name; an unknown one is `bad-options` (the C ABI's
/// unknown `FH_C_*` value).
pub(crate) fn container(name: &str) -> Result<Container, Failure> {
    crate::container(name).map_err(|_| {
        Failure::bad_argument(format!(
            "unknown container {name:?}; use 'auto', 'fasta', 'fhp-fasta', 'gfa', 'gff3', \
             'metadata-yaml' or 'metadata-json'"
        ))
    })
}

/// A path argument: empty or holding NUL is `bad-options` (the C ABI's
/// unreadable path).
fn path_arg(path: Option<PathBuf>, what: &str) -> Result<Option<PathBuf>, Failure> {
    let Some(path) = path else {
        return Ok(None);
    };
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() {
        return Err(Failure::bad_argument(format!("{what} is empty")));
    }
    if bytes.contains(&0) {
        return Err(Failure::bad_argument(format!("{what} holds a NUL byte")));
    }
    Ok(Some(path))
}

/// The named paths of a call (M1, M13.1).
pub(crate) fn paths(
    input: PathBuf,
    output: Option<PathBuf>,
    report: Option<PathBuf>,
    ledgers: Vec<PathBuf>,
    patch: Option<PathBuf>,
) -> Result<MigratePaths, Failure> {
    let input = path_arg(Some(input), "input")?.unwrap_or_default();
    let mut paths = MigratePaths::new(input);
    paths.output = path_arg(output, "output")?;
    paths.report = path_arg(report, "report")?;
    paths.patch = path_arg(patch, "patch")?;
    for (i, ledger) in ledgers.into_iter().enumerate() {
        let ledger = path_arg(Some(ledger), &format!("ledger path {i}"))?.unwrap_or_default();
        paths.ledgers.push(ledger);
    }
    Ok(paths)
}

/// One part of the options (M2), given as JSON text: `operations`, `edits`
/// or `ledger`. Each part is read on its own
/// (`binding::options::migrate_part`): it is one JSON value at most
/// `metadata_bytes` long under the options document's limits (M12, per
/// part), so it cannot set another option, and a message names the part
/// and counts positions from the start of its text.
fn options_part(
    engine: &Engine,
    key: &str,
    text: Option<&[u8]>,
) -> Result<MigrateOptions, Failure> {
    match text {
        None => Ok(MigrateOptions::default()),
        Some(text) => migrate_part(engine, key, text, &mut no_reserve).map(|read| read.options),
    }
}

/// The options of one call (M2) from the binding's arguments.
pub(crate) fn options(
    engine: &Engine,
    operations: Option<&[u8]>,
    edits: Option<&[u8]>,
    ledger: Option<&[u8]>,
    check_only: bool,
    label: Option<String>,
) -> Result<MigrateOptions, Failure> {
    let mut options = MigrateOptions::default();
    options.operations = options_part(engine, "operations", operations)?.operations;
    options.edits = options_part(engine, "edits", edits)?.edits;
    options.ledger = options_part(engine, "ledger", ledger)?.ledger;
    options.check_only = check_only;
    options.label = label;
    Ok(options)
}

/// The M9 document of `m` (`snake_case`, M9: the PyO3 key style) as a
/// dict, or the out-of-memory error document when it cannot be built.
pub(crate) fn report_to_py<'py>(
    py: Python<'py>,
    engine: &Engine,
    m: &Migration,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyAny>> {
    document_to_py(py, &MigrationDocument::new(m, engine), exact_decimals)
        .map_err(|e| no_report(py, engine, m, exact_decimals, e))
}

/// `e`, or for a `MemoryError` the out-of-memory error with its document.
fn no_report(
    py: Python<'_>,
    engine: &Engine,
    m: &Migration,
    exact_decimals: bool,
    e: PyErr,
) -> PyErr {
    if !e.is_instance_of::<PyMemoryError>(py) {
        return e;
    }
    let message = "memory ran out handing the migrate report to Python";
    let error = MigrateError::out_of_memory_after(message, m);
    migrate_err(py, engine, error, exact_decimals)
}

/// `Engine.migrate`: the report, the output (`migrated` without
/// `check_only`) or None, and the report's JSON text (`report_json`: the
/// engine's M9 document unchanged, the text for `--report FILE`).
pub(crate) fn migrated_to_py<'py>(
    py: Python<'py>,
    engine: &Engine,
    mut m: Migration,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyTuple>> {
    let output = m.output.take();
    let report = report_to_py(py, engine, &m, exact_decimals)?;
    let report_json = report_text(py, engine, &m, exact_decimals)?;
    let output = match output {
        Some(bytes) => py_bytes(py, &bytes).map_err(|_| {
            migrate_err(
                py,
                engine,
                MigrateError::out_of_memory_after(
                    "memory ran out handing the migrated output to Python; use a host with more \
                     memory, or migrate file to file",
                    &m,
                ),
                exact_decimals,
            )
        })?,
        None => py.None().into_bound(py),
    };
    PyTuple::new(py, [report, output, report_json])
}

/// The M9 document's JSON text (`Migration::to_json`, `snake_case`, numbers
/// exactly as the engine wrote them) as a `str`.
pub(crate) fn report_text<'py>(
    py: Python<'py>,
    engine: &Engine,
    m: &Migration,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyAny>> {
    write(&MigrationDocument::new(m, engine), KeyStyle::Snake)
        .map_err(crate::failure_to_py)
        .and_then(|text| utf8_to_py(py, &text))
        .map_err(|e| no_report(py, engine, m, exact_decimals, e))
}

/// A document's text as a `str`, fallibly.
fn utf8_to_py<'py>(py: Python<'py>, text: &[u8]) -> PyResult<Bound<'py, PyAny>> {
    Ok(PyString::from_bytes(py, text)?.into_any())
}

/// The ledger (M8) with `entry` merged, as its file's text
/// (`Ledger::rewrite_json`), so a ledger this engine reads but cannot write
/// back is `bad-ledger`.
pub(crate) fn ledger_merge(
    engine: &Engine,
    ledger: &[u8],
    entry: Option<LedgerEntry>,
    source: &str,
) -> Result<Vec<u8>, Failure> {
    let merge = || {
        let mut merged = Ledger::from_json_with(engine, ledger, source)?;
        if let Some(entry) = entry {
            merged.insert(entry)?;
        }
        write_file(&merged.rewrite()?).map_err(|f| match f.code {
            code::RANGE => MigrateError::out_of_memory(NO_LEDGER),
            _ => EngineError::Internal { message: f.message }.into(),
        })
    };
    merge().map_err(Failure::migrate)
}

const NO_LEDGER: &str = "memory ran out handing the ledger to Python";

/// [`ledger_merge`]'s result as a `str`, or its exception.
pub(crate) fn ledger_to_py<'py>(
    py: Python<'py>,
    engine: &Engine,
    merged: Result<Vec<u8>, Failure>,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let text = merged.map_err(|f| failure_err(py, engine, f, exact_decimals))?;
    utf8_to_py(py, &text).map_err(|e| {
        if e.is_instance_of::<PyMemoryError>(py) {
            migrate_err(
                py,
                engine,
                MigrateError::out_of_memory(NO_LEDGER),
                exact_decimals,
            )
        } else {
            e
        }
    })
}

/// What a `migrate_path` result has done with its output.
struct PathState {
    /// The pending output (a `migrated` result not yet committed).
    pending: Option<PathMigration>,
    /// `commit` ran (whatever its outcome).
    committed: bool,
    /// `commit` succeeded: a migrated output is in place.
    committed_ok: bool,
    /// `close` ran: an uncommitted output was deleted.
    closed: bool,
}

/// A `migrate_path` result (M13.1 `PathMigration`): the report, and for
/// `migrated` the output written and synced to a temporary file beside the
/// target, renamed into place by `commit` and deleted by `close`.
#[pyclass(
    frozen,
    module = "fair_bioheaders_tools._native",
    name = "NativePathMigration"
)]
pub(crate) struct NativePathMigration {
    engine: Engine,
    exact_decimals: bool,
    report: Py<PyAny>,
    report_json: Py<PyAny>,
    migrated: bool,
    check_only: bool,
    entry: Option<LedgerEntry>,
    state: Mutex<PathState>,
}

impl NativePathMigration {
    pub(crate) fn new(
        py: Python<'_>,
        engine: &Engine,
        pm: PathMigration,
        check_only: bool,
        exact_decimals: bool,
    ) -> PyResult<NativePathMigration> {
        let report = report_to_py(py, engine, &pm.migration, exact_decimals)?.unbind();
        let report_json = report_text(py, engine, &pm.migration, exact_decimals)?.unbind();
        Ok(NativePathMigration {
            engine: engine.clone(),
            exact_decimals,
            report,
            report_json,
            migrated: pm.migration.status
                == fair_bioheaders_tools::migrate::MigrateStatus::Migrated,
            check_only,
            entry: pm.migration.ledger_entry.clone(),
            state: Mutex::new(PathState {
                pending: Some(pm),
                committed: false,
                committed_ok: false,
                closed: false,
            }),
        })
    }

    fn state(&self) -> PyResult<std::sync::MutexGuard<'_, PathState>> {
        self.state
            .lock()
            .map_err(|_| misuse("the migrate result is poisoned by an earlier failure"))
    }
}

#[pymethods]
impl NativePathMigration {
    /// The M9 document (`snake_case`).
    #[getter]
    fn report(&self, py: Python<'_>) -> Py<PyAny> {
        self.report.clone_ref(py)
    }

    /// The M9 document's JSON text, unchanged (`report_json`).
    #[getter]
    fn report_json(&self, py: Python<'_>) -> Py<PyAny> {
        self.report_json.clone_ref(py)
    }

    /// Rename a `migrated` output into place (M10.6) and return the
    /// report. A result with no output commits nothing. The output target
    /// is checked again first (`same-file`). A second commit, also after a
    /// failed one, and a commit after `close` are `RuntimeError`.
    fn commit(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let pending = {
            let mut state = self.state()?;
            if state.closed {
                return Err(misuse(
                    "the migrate result is closed: its temporary output was deleted",
                ));
            }
            if state.committed {
                return Err(misuse(
                    "the migrate result was already committed, or its commit failed",
                ));
            }
            state.committed = true;
            state.pending.take()
        };
        if let Some(pm) = pending {
            py.detach(|| pm.commit())
                .map_err(|e| migrate_err(py, &self.engine, e, self.exact_decimals))?;
        }
        self.state()?.committed_ok = true;
        Ok(self.report.clone_ref(py))
    }

    /// The ledger (M8) with this result's entry merged into `ledger`
    /// (`snake_case`). `RuntimeError`: a `check_only` result (a check
    /// writes no ledger; its would-be entry is in the report only, M8.3),
    /// and a `migrated` result before a successful `commit` (the entry
    /// would name an output that is not in place).
    #[pyo3(signature = (ledger, source))]
    fn ledger_merge<'py>(
        &self,
        py: Python<'py>,
        ledger: &[u8],
        source: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        if self.check_only {
            return Err(misuse(
                "a check_only result writes no ledger: its would-be entry is in the report \
                 (ledger_entry)",
            ));
        }
        if self.migrated && !self.state()?.committed_ok {
            return Err(misuse(
                "the migrated output is not in place: commit() must succeed before the ledger \
                 names it",
            ));
        }
        let entry = self.entry.clone();
        let merged = py.detach(|| ledger_merge(&self.engine, ledger, entry, source));
        ledger_to_py(py, &self.engine, merged, self.exact_decimals)
    }

    /// Delete an uncommitted output now (idempotent).
    fn close(&self, py: Python<'_>) -> PyResult<()> {
        let pending = {
            let mut state = self.state()?;
            state.closed = true;
            state.pending.take()
        };
        // Dropping the pending output deletes its temporary file.
        py.detach(|| drop(pending));
        Ok(())
    }
}

/// An `AtomicOutput` (M13.1): a file written beside its target and renamed
/// into place by `commit`; `close` without a commit deletes it.
#[pyclass(
    frozen,
    module = "fair_bioheaders_tools._native",
    name = "NativeAtomicOutput"
)]
pub(crate) struct NativeAtomicOutput {
    engine: Engine,
    slot: Mutex<Slot>,
}

/// The handle of an `AtomicOutput` and why it is absent.
struct Slot {
    /// `None` while a write or commit holds it, once committed (or once a
    /// commit failed) and once closed.
    output: Option<AtomicOutput>,
    /// Why `output` is `None`: the `RuntimeError` text.
    why: &'static str,
    /// `close` ran. A write in flight then discards the handle (deleting
    /// the temporary file) instead of putting it back.
    closed: bool,
}

impl NativeAtomicOutput {
    pub(crate) fn create(
        py: Python<'_>,
        engine: &Engine,
        target: PathBuf,
    ) -> PyResult<NativeAtomicOutput> {
        let target = path_arg(Some(target), "target")
            .map_err(|f| failure_err(py, engine, f, false))?
            .unwrap_or_default();
        let output = py
            .detach(|| AtomicOutput::create(&target))
            .map_err(|e| migrate_err(py, engine, e, false))?;
        Ok(NativeAtomicOutput {
            engine: engine.clone(),
            slot: Mutex::new(Slot {
                output: Some(output),
                why: "",
                closed: false,
            }),
        })
    }

    fn slot(&self) -> PyResult<std::sync::MutexGuard<'_, Slot>> {
        self.slot
            .lock()
            .map_err(|_| misuse("the atomic output is poisoned by an earlier failure"))
    }

    fn take(&self, why: &'static str) -> PyResult<AtomicOutput> {
        let mut slot = self.slot()?;
        match slot.output.take() {
            Some(output) => {
                slot.why = why;
                Ok(output)
            }
            None => Err(misuse(slot.why)),
        }
    }

    /// Return the handle after a write; once `close` has run meanwhile,
    /// discard it (deleting the temporary file) and say so.
    fn put_back(&self, py: Python<'_>, output: AtomicOutput) -> PyResult<()> {
        let mut slot = self.slot()?;
        if slot.closed {
            drop(slot);
            py.detach(|| drop(output));
            return Err(misuse(CLOSED));
        }
        slot.output = Some(output);
        slot.why = "";
        Ok(())
    }
}

const IN_USE: &str = "the atomic output is in use by another thread";
const COMMITTED: &str = "the atomic output was already committed, or its commit failed";
const CLOSED: &str = "the atomic output is closed: its temporary file was deleted";

#[pymethods]
impl NativeAtomicOutput {
    /// Append bytes (`bytes`, `bytearray` or `memoryview`) to the temporary
    /// file. A wrong type is `TypeError` and leaves the file as it was.
    /// `RuntimeError` after a commit (also a failed one) or `close`, also
    /// a `close` while this write ran (the file is then deleted).
    fn write(&self, py: Python<'_>, data: &Bound<'_, PyAny>) -> PyResult<usize> {
        // The argument first, so a bad one never costs the handle.
        let owned: Option<Vec<u8>> = if data.cast::<PyBytes>().is_ok() {
            None
        } else if data.cast::<pyo3::types::PyByteArray>().is_ok()
            || data.cast::<pyo3::types::PyMemoryView>().is_ok()
        {
            let copy = py.import("builtins")?.getattr("bytes")?.call1((data,))?;
            Some(copy.cast::<PyBytes>()?.as_bytes().to_vec())
        } else {
            return Err(pyo3::exceptions::PyTypeError::new_err(format!(
                "data must be bytes, bytearray or memoryview, not {}",
                data.get_type().name()?
            )));
        };
        let mut output = self.take(IN_USE)?;
        let result = match &owned {
            Some(bytes) => py.detach(|| output.write_all(bytes).map(|()| bytes.len())),
            None => {
                let slice: &[u8] = data.cast::<PyBytes>()?.as_bytes();
                py.detach(|| output.write_all(slice).map(|()| slice.len()))
            }
        };
        self.put_back(py, output)?;
        result.map_err(|e| migrate_err(py, &self.engine, e, false))
    }

    /// Flush and sync the file, rename it over the target, sync the
    /// directory (Unix). A failure deletes the temporary file and leaves
    /// the target as it was. A second commit (also after a failed one) and
    /// a commit after `close` are `RuntimeError`.
    fn commit(&self, py: Python<'_>) -> PyResult<()> {
        let output = self.take(COMMITTED)?;
        py.detach(|| output.commit())
            .map_err(|e| migrate_err(py, &self.engine, e, false))
    }

    /// Delete the temporary file of an uncommitted output (idempotent).
    /// During another thread's write it marks the output closed: that
    /// write deletes the file and raises, and later calls raise. A commit
    /// in flight is not cancelled: it holds the handle and completes.
    fn close(&self, py: Python<'_>) -> PyResult<()> {
        let mut slot = self.slot()?;
        if slot.closed {
            return Ok(());
        }
        let output = slot.output.take();
        if output.is_some() || slot.why == IN_USE {
            slot.closed = true;
            slot.why = CLOSED;
        }
        drop(slot);
        if let Some(output) = output {
            py.detach(|| drop(output));
        }
        Ok(())
    }
}
