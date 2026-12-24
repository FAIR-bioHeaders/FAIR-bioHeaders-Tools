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

use crate::{InternalError, MigrateUsageError, py_bytes, py_decimal, py_int, py_text, to_py_err};
use fair_bioheaders_tools::migrate::{
    AtomicOutput, Ledger, LedgerEntry, MigrateError, MigrateOptions, MigratePaths, Migration,
    PathMigration,
};
use fair_bioheaders_tools::{Container, Engine};
use pyo3::exceptions::{PyMemoryError, PyRuntimeError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyTuple};
use std::path::PathBuf;
use std::sync::Mutex;

/// A JSON value of an engine document as Python objects: numbers are
/// `int` (exact, any size) or, for a decimal, `float` or, with
/// `exact_decimals`, `decimal.Decimal` (as every other result converts
/// them). A Python allocation that fails raises `MemoryError`; one that
/// PyO3 cannot report as an error panics, which Python sees as
/// `pyo3_runtime.PanicException`.
pub(crate) fn json_to_py<'py>(
    py: Python<'py>,
    value: &serde_json::Value,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyAny>> {
    use serde_json::Value as J;
    Ok(match value {
        J::Null => py.None().into_bound(py),
        J::Bool(b) => b.into_pyobject(py)?.to_owned().into_any(),
        J::Number(n) => number_to_py(py, &n.to_string(), exact_decimals)?,
        J::String(s) => py_text(py, s)?,
        J::Array(items) => {
            let list = pyo3::types::PyList::empty(py);
            for item in items {
                list.append(json_to_py(py, item, exact_decimals)?)?;
            }
            list.into_any()
        }
        J::Object(members) => {
            let dict = PyDict::new(py);
            for (key, item) in members {
                dict.set_item(py_text(py, key)?, json_to_py(py, item, exact_decimals)?)?;
            }
            dict.into_any()
        }
    })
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
pub(crate) fn migrate_err(
    py: Python<'_>,
    engine: &Engine,
    e: &MigrateError,
    exact_decimals: bool,
) -> PyErr {
    let err = match e {
        MigrateError::Usage { code, pointer, .. } => {
            let err = MigrateUsageError::new_err(e.to_string());
            let value = err.value(py);
            // Attributes on a fresh exception instance only fail when
            // memory runs out; the exception is raised either way.
            let _ = value.setattr("code", code.as_str());
            let _ = value.setattr("pointer", pointer.as_deref());
            err
        }
        MigrateError::OutOfMemory { .. } => PyMemoryError::new_err(e.to_string()),
        MigrateError::Engine { error, .. } => to_py_err(error.clone()),
        _ => InternalError::new_err(e.to_string()),
    };
    match json_to_py(py, &e.to_json_value(engine), exact_decimals) {
        Ok(document) => {
            let _ = err.value(py).setattr("document", document);
            err
        }
        // The document could not be built (memory): raise that instead,
        // as the C ABI does when it cannot copy one.
        Err(conversion) => conversion,
    }
}

/// Host misuse of a handle's state: `RuntimeError`, plain text (T054a
/// item 29; the C ABI's `FH_E_STATE`).
fn misuse(message: &str) -> PyErr {
    PyRuntimeError::new_err(message.to_owned())
}

/// A container by name; an unknown one is `bad-options` (the C ABI's
/// unknown `FH_C_*` value).
pub(crate) fn container(name: &str) -> Result<Container, MigrateError> {
    crate::container(name).map_err(|_| {
        MigrateError::bad_options(format!(
            "unknown container {name:?}; use 'auto', 'fasta', 'fhp-fasta', 'gfa', 'gff3', \
             'metadata-yaml' or 'metadata-json'"
        ))
    })
}

/// A path argument: empty or holding NUL is `bad-options` (the C ABI's
/// unreadable path).
fn path_arg(path: Option<PathBuf>, what: &str) -> Result<Option<PathBuf>, MigrateError> {
    let Some(path) = path else {
        return Ok(None);
    };
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() {
        return Err(MigrateError::bad_options(format!("{what} is empty")));
    }
    if bytes.contains(&0) {
        return Err(MigrateError::bad_options(format!(
            "{what} holds a NUL byte"
        )));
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
) -> Result<MigratePaths, MigrateError> {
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
/// (`MigrateOptions::from_part_json`): it is one JSON value at most
/// `metadata_bytes` long under the options document's limits (M12, per
/// part), so it cannot set another option, and a message names the part
/// and counts positions from the start of its text.
fn options_part(
    engine: &Engine,
    key: &str,
    text: Option<&[u8]>,
) -> Result<MigrateOptions, MigrateError> {
    match text {
        None => Ok(MigrateOptions::default()),
        Some(text) => MigrateOptions::from_part_json(engine, key, text),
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
) -> Result<MigrateOptions, MigrateError> {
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
    json_to_py(py, &m.to_json_value(engine), exact_decimals).map_err(|e| {
        if e.is_instance_of::<PyMemoryError>(py) {
            migrate_err(
                py,
                engine,
                &MigrateError::out_of_memory_after(
                    "memory ran out handing the migrate report to Python",
                    m,
                ),
                exact_decimals,
            )
        } else {
            e
        }
    })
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
                &MigrateError::out_of_memory_after(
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
    py_text(py, &m.to_json(engine)).map_err(|e| {
        if e.is_instance_of::<PyMemoryError>(py) {
            migrate_err(
                py,
                engine,
                &MigrateError::out_of_memory_after(
                    "memory ran out handing the migrate report to Python",
                    m,
                ),
                exact_decimals,
            )
        } else {
            e
        }
    })
}

/// The ledger (M8) with `entry` merged: `Ledger::rewrite_json`, so a ledger
/// this engine reads but cannot write back is `bad-ledger`.
pub(crate) fn ledger_merge(
    engine: &Engine,
    ledger: &[u8],
    entry: Option<LedgerEntry>,
    source: &str,
) -> Result<String, MigrateError> {
    let mut merged = Ledger::from_json_with(engine, ledger, source)?;
    if let Some(entry) = entry {
        merged.insert(entry)?;
    }
    merged.rewrite_json()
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
                .map_err(|e| migrate_err(py, &self.engine, &e, self.exact_decimals))?;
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
    fn ledger_merge(&self, py: Python<'_>, ledger: &[u8], source: &str) -> PyResult<String> {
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
        py.detach(|| ledger_merge(&self.engine, ledger, entry, source))
            .map_err(|e| migrate_err(py, &self.engine, &e, self.exact_decimals))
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
            .map_err(|e| migrate_err(py, engine, &e, false))?
            .unwrap_or_default();
        let output = py
            .detach(|| AtomicOutput::create(&target))
            .map_err(|e| migrate_err(py, engine, &e, false))?;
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
        result.map_err(|e| migrate_err(py, &self.engine, &e, false))
    }

    /// Flush and sync the file, rename it over the target, sync the
    /// directory (Unix). A failure deletes the temporary file and leaves
    /// the target as it was. A second commit (also after a failed one) and
    /// a commit after `close` are `RuntimeError`.
    fn commit(&self, py: Python<'_>) -> PyResult<()> {
        let output = self.take(COMMITTED)?;
        py.detach(|| output.commit())
            .map_err(|e| migrate_err(py, &self.engine, &e, false))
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
