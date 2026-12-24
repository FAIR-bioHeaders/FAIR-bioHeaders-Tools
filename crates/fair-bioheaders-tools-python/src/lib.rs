// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `fair_bioheaders_tools._native`: the PyO3 binding of the engine over the
//! safe Rust API (Tools#207 sections 4-6). Results are converted eagerly into
//! Python objects; no engine handle other than the engine and stream objects
//! reaches Python. Engine work runs with the interpreter detached.

use fair_bioheaders_tools::fhgm::RuleEvidence;
use fair_bioheaders_tools::{
    ClaimVerdict, CombineError, Container, Diagnostic, Engine, EngineBuilder, EngineError,
    FhgmContract, FhgmError, FhgmOptions, FhgmReport, GenomeInput, GenomeMatch,
    GenomeReferenceResult, GenomeSource, HeaderReport, HeaderReportError, InputSource, Layer,
    LimitKind, NotCheckedReason, NumberKind, Operation, ParentDisposition, ParentLinkOptions,
    ParentLinkReport, ParentSource, ReferenceParent, Report, SeqCol, SeqColError, StripBytesError,
    StripError, StripSummary, Value, Verifier, VitalStats, VitalStatsError,
};
use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyOSError, PyValueError};
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList, PyString, PyTuple};
use std::collections::BTreeMap;
use std::sync::Mutex;

mod migrate;

create_exception!(
    _native,
    EngineErrorBase,
    PyException,
    "A call failure of the engine (never a verdict)."
);
create_exception!(
    _native,
    InternalError,
    EngineErrorBase,
    "A contained internal failure (panic) of the engine."
);
create_exception!(
    _native,
    CancelledError,
    EngineErrorBase,
    "The stream was cancelled."
);
create_exception!(
    _native,
    StateError,
    EngineErrorBase,
    "The stream is finished, in use or poisoned."
);
create_exception!(
    _native,
    MigrateUsageError,
    PyValueError,
    "A migrate usage error (contracts/migrate.md M6.5): `code`, `pointer` and `document`."
);
create_exception!(
    _native,
    ProfileError,
    EngineErrorBase,
    "The requested profile or draft lane is not available."
);

fn to_py_err(e: EngineError) -> PyErr {
    match e {
        // OSError(errno, strerror[, filename]) is the errno's subclass
        // (FileNotFoundError, IsADirectoryError, ...), as Python's open()
        // raises it.
        EngineError::Io {
            os_error: Some(code),
            path,
            ..
        } => {
            let strerror = std::io::Error::from_raw_os_error(code)
                .to_string()
                .trim_end_matches(&format!(" (os error {code})"))
                .to_owned();
            match path {
                Some(path) => PyOSError::new_err((code, strerror, path.into_os_string())),
                None => PyOSError::new_err((code, strerror)),
            }
        }
        EngineError::Io { message, .. } => PyOSError::new_err(message),
        EngineError::Cancelled => CancelledError::new_err("cancelled"),
        EngineError::InvalidArgument { message } => PyValueError::new_err(message),
        EngineError::IncompatibleProfile { message } => ProfileError::new_err(message),
        EngineError::State { message } => StateError::new_err(message),
        EngineError::Internal { message } => InternalError::new_err(message),
        // The gzip decoder's memory ran out (Tools#310): the host's condition.
        EngineError::DecoderMemory(m) => {
            pyo3::exceptions::PyMemoryError::new_err(m.out_of_memory_message())
        }
    }
}

fn to_py_err_export(e: fair_bioheaders_tools::ExportError) -> PyErr {
    match e {
        fair_bioheaders_tools::ExportError::Table(me) => {
            PyValueError::new_err(format!("microdata table: {me}"))
        }
        fair_bioheaders_tools::ExportError::Metadata(ce) => match ce {
            fair_bioheaders_tools::combine::CombineError::Rejected(d) => {
                PyValueError::new_err(format!("metadata contract: {} {}", d.code, d.message))
            }
            fair_bioheaders_tools::combine::CombineError::OutOfMemory(m) => {
                pyo3::exceptions::PyMemoryError::new_err(m)
            }
            fair_bioheaders_tools::combine::CombineError::Engine(ee) => to_py_err(ee),
        },
    }
}

/// A read operation by name: the engine's two operations, or
/// `"validate-whole"`, a Validate that frames and decodes the whole input
/// (`Engine::validate_whole_stream`; specs/018).
#[derive(Clone, Copy)]
enum ReadOp {
    Op(Operation),
    ValidateWhole,
}

/// The operation names `read_op` accepts (`OPERATIONS` in Python).
const OPERATIONS: [&str; 3] = ["validate", "validate-whole", "verify"];

fn read_op(name: &str) -> PyResult<ReadOp> {
    match name {
        "validate" => Ok(ReadOp::Op(Operation::Validate)),
        "verify" => Ok(ReadOp::Op(Operation::Verify)),
        "validate-whole" => Ok(ReadOp::ValidateWhole),
        other => Err(PyValueError::new_err(format!(
            "unknown operation {other:?}; use 'validate', 'validate-whole' or 'verify'"
        ))),
    }
}

fn container(name: &str) -> PyResult<Container> {
    Ok(match name {
        "auto" => Container::Auto,
        "fasta" => Container::Fasta,
        "fhp-fasta" => Container::FhpFasta,
        "gfa" => Container::Gfa,
        "gff3" => Container::Gff3,
        "metadata-yaml" => Container::MetadataYaml,
        "metadata-json" => Container::MetadataJson,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown container {other:?}"
            )));
        }
    })
}

/// A container that must be named (the writers do not sniff, as the C ABI
/// refuses FH_C_AUTO).
fn explicit_container(name: &str, what: &str) -> PyResult<Container> {
    match container(name)? {
        Container::Auto => Err(PyValueError::new_err(format!(
            "{what} must be an explicit container, not 'auto'"
        ))),
        c => Ok(c),
    }
}

/// A sequence container for combine (checked before anything is read, as
/// the C ABI does).
fn sequence_container(name: &str) -> PyResult<Container> {
    match container(name)? {
        c @ (Container::Fasta | Container::FhpFasta | Container::Gfa | Container::Gff3) => Ok(c),
        _ => Err(PyValueError::new_err(
            "the sequence container must be 'fasta', 'fhp-fasta', 'gfa' or 'gff3'",
        )),
    }
}

fn limit_kind(name: &str) -> PyResult<LimitKind> {
    LimitKind::ALL
        .iter()
        .copied()
        .find(|k| k.as_str() == name)
        .ok_or_else(|| PyValueError::new_err(format!("unknown limit {name:?}")))
}

/// Convert the exact value tree into Python objects.
fn export_family(name: &str) -> PyResult<fair_bioheaders_tools::microdata::Family> {
    Ok(match name {
        "FHR" | "fhr" => fair_bioheaders_tools::microdata::Family::Fhr,
        "FHP" | "fhp" => fair_bioheaders_tools::microdata::Family::Fhp,
        "FHGFF3" | "fhgff3" => fair_bioheaders_tools::microdata::Family::Fhgff3,
        "FHT" | "fht" => fair_bioheaders_tools::microdata::Family::Fht,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown family {other:?} (supported: FHR, FHP, FHGFF3; FHT is not yet supported)"
            )));
        }
    })
}

fn export_format(name: &str) -> PyResult<fair_bioheaders_tools::ExportFormat> {
    Ok(match name {
        "yaml" | "yml" | "metadata-yaml" => fair_bioheaders_tools::ExportFormat::MetadataYaml,
        "json" | "metadata-json" => fair_bioheaders_tools::ExportFormat::MetadataJson,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown export format {other:?} (supported: yaml, json)"
            )));
        }
    })
}

/// `decimal.Decimal(text)` for a number's canonical text, built as
/// `Decimal((sign, digits, exponent))` from the sign, digits and exponent
/// `Decimal(text)` parses from it: the same value and representation, without
/// `Decimal(str)`'s conversion of the digits to an `int`, which the
/// pure-Python `_pydecimal` (used where `_decimal` is not built, for example
/// CPython 3.15 test runners) refuses past Python's 4,300-digit limit.
fn py_decimal<'py>(py: Python<'py>, text: &str) -> PyResult<Bound<'py, PyAny>> {
    let malformed = || PyValueError::new_err(format!("not a canonical number: {text:.40}"));
    let (negative, body) = match text.strip_prefix('-') {
        Some(body) => (true, body),
        None => (false, text),
    };
    let (significand, exponent) = match body.split_once('e') {
        Some((significand, exponent)) => (
            significand,
            exponent.parse::<i64>().map_err(|_| malformed())?,
        ),
        None => (body, 0),
    };
    let (whole, fraction) = significand.split_once('.').unwrap_or((significand, ""));
    // Positional text has no exponent, so this cannot overflow.
    let exponent = i64::try_from(fraction.len())
        .ok()
        .and_then(|length| exponent.checked_sub(length))
        .ok_or_else(malformed)?;
    if !whole
        .bytes()
        .chain(fraction.bytes())
        .all(|b| b.is_ascii_digit())
    {
        return Err(malformed());
    }
    let mut digits: Vec<u8> = whole
        .bytes()
        .chain(fraction.bytes())
        .skip_while(|&b| b == b'0')
        .map(|b| b - b'0')
        .collect();
    if digits.is_empty() {
        digits.push(0);
    }
    let parts = (u8::from(negative), PyTuple::new(py, digits)?, exponent);
    py.import("decimal")?.getattr("Decimal")?.call1((parts,))
}

/// An integer `Number` as a Python `int`, exactly, at any size. Beyond
/// `i64` it is built from the exact `BigInt`'s bytes (`int.from_bytes`):
/// `int(str)` and `int(Decimal)` are bound by Python's integer
/// string-conversion digit limit (`int(Decimal)` too under the pure-Python
/// `_pydecimal`), and the canonical text was `<digits>e0` past 1,000 digits
/// before Tools#335, which `int()` rejects.
pub(crate) fn py_int<'py>(
    py: Python<'py>,
    n: &fair_bioheaders_tools::Number,
) -> PyResult<Bound<'py, PyAny>> {
    if let Some(i) = n.as_i64() {
        return Ok(i.into_pyobject(py)?.into_any());
    }
    let exact = n
        .to_bigint()
        .ok_or_else(|| PyValueError::new_err("integer value cannot be expanded exactly"))?;
    let bytes = PyBytes::new(py, &exact.to_signed_bytes_be());
    let kwargs = PyDict::new(py);
    kwargs.set_item("signed", true)?;
    py.import("builtins")?
        .getattr("int")?
        .getattr("from_bytes")?
        .call((bytes, "big"), Some(&kwargs))
}

fn value_to_py<'py>(
    py: Python<'py>,
    value: &Value,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyAny>> {
    Ok(match value {
        Value::Null => py.None().into_bound(py),
        Value::Bool(b) => b.into_pyobject(py)?.to_owned().into_any(),
        Value::Number(n) => match n.kind() {
            NumberKind::Int => py_int(py, n)?,
            NumberKind::Decimal if exact_decimals => py_decimal(py, &n.canonical())?,
            NumberKind::Decimal => {
                // The correctly rounded nearest double of the exact value,
                // which is what PyYAML and json produce from the same text.
                let f = n.to_f64();
                f.into_pyobject(py)?.into_any()
            }
        },
        Value::String(s) => s.into_pyobject(py)?.into_any(),
        Value::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(value_to_py(py, item, exact_decimals)?)?;
            }
            list.into_any()
        }
        Value::Object(items) => {
            let dict = PyDict::new(py);
            for (key, item) in items {
                dict.set_item(key, value_to_py(py, item, exact_decimals)?)?;
            }
            dict.into_any()
        }
    })
}

fn diagnostic_to_py<'py>(py: Python<'py>, d: &Diagnostic) -> PyResult<Bound<'py, PyDict>> {
    let item = PyDict::new(py);
    item.set_item("severity", d.severity.as_str())?;
    item.set_item("code", d.code)?;
    item.set_item("rule", d.rule)?;
    item.set_item("layer", d.layer.as_str())?;
    item.set_item("message", &d.message)?;
    item.set_item("header_line", d.location.header_line)?;
    item.set_item("byte_offset", d.location.byte_offset)?;
    item.set_item("byte_len", d.location.byte_len)?;
    item.set_item("json_pointer", d.location.json_pointer.as_deref())?;
    Ok(item)
}

/// Project a strip result: a framing rejection is a verdict, call failures
/// raise. `streamed` is false when the payload was being collected for
/// return (nothing reached the caller), so a rejection reports 0 written
/// bytes.
fn strip_to_py<'py>(
    py: Python<'py>,
    result: Result<(Option<Vec<u8>>, StripSummary), StripError>,
    streamed: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    match result {
        Ok((payload, summary)) => {
            out.set_item("status", "stripped")?;
            // Copied fallibly: memory that runs out raises MemoryError, not
            // a panic (spec 017 T013g); the payload is freed first.
            let payload = match payload {
                Some(p) => Some(py_bytes(py, &p)?),
                None => None,
            };
            out.set_item("payload", payload)?;
            out.set_item("header_lines", summary.header_lines)?;
            out.set_item("header_bytes", summary.header_bytes)?;
            out.set_item("payload_bytes", summary.payload_bytes)?;
            out.set_item("written_bytes", summary.payload_bytes)?;
            out.set_item("diagnostic", py.None())?;
        }
        Err(StripError::Framing {
            diagnostic,
            written_bytes,
        }) => {
            out.set_item("status", "rejected")?;
            out.set_item("payload", py.None())?;
            out.set_item("header_lines", py.None())?;
            out.set_item("header_bytes", py.None())?;
            out.set_item("payload_bytes", py.None())?;
            out.set_item("written_bytes", if streamed { written_bytes } else { 0 })?;
            out.set_item("diagnostic", diagnostic_to_py(py, &diagnostic)?)?;
        }
        Err(StripError::Engine(e)) => return Err(to_py_err(e)),
    }
    Ok(out)
}

/// A Python binary file object as `std::io::Read`. The interpreter stays
/// attached (each call needs it); a Python exception is kept and re-raised
/// unchanged after the engine returns.
/// A file whose first read error is kept, so that it can be raised as the
/// `OSError` subclass Python's `read()` would raise, with the path.
struct FileReader<'a> {
    file: std::fs::File,
    failure: &'a std::sync::Mutex<Option<std::io::Error>>,
}

impl std::io::Read for FileReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            match std::io::Read::read(&mut self.file, buf) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let kept = match e.raw_os_error() {
                        Some(code) => std::io::Error::from_raw_os_error(code),
                        None => std::io::Error::new(e.kind(), e.to_string()),
                    };
                    if let Ok(mut slot) = self.failure.lock() {
                        slot.get_or_insert(kept);
                    }
                    return Err(e);
                }
                ok => return ok,
            }
        }
    }
}

struct PyReader<'a, 'py> {
    obj: &'a Bound<'py, PyAny>,
    error: &'a std::cell::RefCell<Option<PyErr>>,
}

impl std::io::Read for PyReader<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let chunk = self.obj.call_method1("read", (buf.len(),)).and_then(|c| {
            if c.is_none() {
                // A non-blocking stream with no data yet: treat as empty
                // is wrong (it would end the input), so refuse.
                Err(PyValueError::new_err(
                    "the source returned None (non-blocking streams are not supported)",
                ))
            } else {
                c.extract::<Vec<u8>>().map_err(|_| {
                    pyo3::exceptions::PyTypeError::new_err("expected a binary file object")
                })
            }
        });
        match chunk {
            Ok(bytes) => {
                if bytes.len() > buf.len() {
                    *self.error.borrow_mut() = Some(PyValueError::new_err(
                        "the source returned more bytes than requested",
                    ));
                    return Err(std::io::Error::other("python read failed"));
                }
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            Err(e) => {
                *self.error.borrow_mut() = Some(e);
                Err(std::io::Error::other("python read failed"))
            }
        }
    }
}

/// A Python binary file object as `std::io::Write` (see [`PyReader`]).
struct PyWriter<'a, 'py> {
    obj: &'a Bound<'py, PyAny>,
    error: &'a std::cell::RefCell<Option<PyErr>>,
}

impl std::io::Write for PyWriter<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let py = self.obj.py();
        let mut done = 0;
        // `write` on a raw file may write less than asked; loop until all
        // bytes are accepted (None, a non-blocking raw stream, is refused).
        while done < buf.len() {
            match self
                .obj
                .call_method1("write", (PyBytes::new(py, &buf[done..]),))
                .and_then(|n| {
                    if n.is_none() {
                        Err(PyValueError::new_err(
                            "the output returned None (non-blocking streams are not supported)",
                        ))
                    } else {
                        n.extract::<usize>()
                    }
                }) {
                Ok(0) => {
                    *self.error.borrow_mut() =
                        Some(PyOSError::new_err("the output accepted no bytes"));
                    return Err(std::io::Error::other("python write failed"));
                }
                Ok(n) => done += n.min(buf.len() - done),
                Err(e) => {
                    *self.error.borrow_mut() = Some(e);
                    return Err(std::io::Error::other("python write failed"));
                }
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A Python buffer: `bytes` borrowed without a copy, anything else copied
/// once (the Python shim passes only `bytes`).
enum Buffer<'py> {
    Borrowed(Bound<'py, PyBytes>),
    Owned(Vec<u8>),
}

impl<'py> Buffer<'py> {
    fn of(data: &Bound<'py, PyAny>) -> PyResult<Buffer<'py>> {
        match data.cast::<PyBytes>() {
            Ok(b) => Ok(Buffer::Borrowed(b.clone())),
            Err(_) => Ok(Buffer::Owned(data.extract()?)),
        }
    }

    fn slice(&self) -> &[u8] {
        match self {
            Buffer::Borrowed(b) => b.as_bytes(),
            Buffer::Owned(v) => v,
        }
    }
}

/// A parent-link input: `bytes` borrowed, another buffer copied, or a `str`
/// path the engine reads in chunks.
enum Input<'py> {
    Borrowed(Bound<'py, PyBytes>),
    Owned(Vec<u8>),
    Path(std::path::PathBuf),
}

impl<'py> Input<'py> {
    fn of(data: &Bound<'py, PyAny>) -> PyResult<Input<'py>> {
        if let Ok(b) = data.cast::<PyBytes>() {
            return Ok(Input::Borrowed(b.clone()));
        }
        if data.cast::<PyString>().is_ok() {
            let path: std::path::PathBuf = data.extract()?;
            if path.to_string_lossy().contains('\0') {
                return Err(PyValueError::new_err("embedded null byte in path"));
            }
            return Ok(Input::Path(path));
        }
        Ok(Input::Owned(data.extract::<Vec<u8>>()?))
    }

    fn source(&self) -> InputSource<'_> {
        match self {
            Input::Borrowed(b) => InputSource::Bytes(b.as_bytes()),
            Input::Owned(v) => InputSource::Bytes(v),
            Input::Path(p) => InputSource::Path(p),
        }
    }
}

/// Combine's metadata: bytes, or a path read streaming.
enum Metadata {
    Bytes(Vec<u8>),
    Path(std::path::PathBuf),
}

impl Metadata {
    fn of(data: &Bound<'_, PyAny>) -> PyResult<Metadata> {
        if let Ok(b) = data.cast::<PyBytes>() {
            return Ok(Metadata::Bytes(b.as_bytes().to_vec()));
        }
        Ok(Metadata::Path(data.extract()?))
    }

    fn read(&self, engine: &Engine, c: Container) -> Result<Value, CombineError> {
        match self {
            Metadata::Bytes(b) => engine.read_metadata(c, b),
            Metadata::Path(p) => engine.read_metadata_path(c, p),
        }
    }

    fn path(&self) -> Option<&std::path::Path> {
        match self {
            Metadata::Path(p) => Some(p),
            Metadata::Bytes(_) => None,
        }
    }
}

/// A combine/convert result. A rejection is a verdict (status "rejected"
/// with one diagnostic); call failures raise (`MemoryError` when memory runs
/// out holding the output).
fn written_to_py<'py>(
    py: Python<'py>,
    output: Option<&[u8]>,
    header_type: &str,
    checksum: Option<&str>,
    output_bytes: u64,
    warnings: &[Diagnostic],
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("status", "written")?;
    let output = match output {
        Some(o) => py_bytes(py, o)?,
        None => py.None().into_bound(py),
    };
    out.set_item("output", output)?;
    out.set_item("header_type", header_type)?;
    out.set_item("checksum", checksum)?;
    out.set_item("output_bytes", output_bytes)?;
    let list = PyList::empty(py);
    for d in warnings {
        list.append(diagnostic_to_py(py, d)?)?;
    }
    out.set_item("warnings", list)?;
    out.set_item("diagnostic", py.None())?;
    Ok(out)
}

fn rejected_to_py<'py>(py: Python<'py>, error: CombineError) -> PyResult<Bound<'py, PyDict>> {
    match error {
        CombineError::Rejected(d) => {
            let out = PyDict::new(py);
            out.set_item("status", "rejected")?;
            out.set_item("output", py.None())?;
            out.set_item("header_type", py.None())?;
            out.set_item("checksum", py.None())?;
            out.set_item("output_bytes", 0)?;
            out.set_item("warnings", PyList::empty(py))?;
            out.set_item("diagnostic", diagnostic_to_py(py, &d)?)?;
            Ok(out)
        }
        // Running out of memory is the host's condition, not a verdict.
        CombineError::OutOfMemory(m) => Err(pyo3::exceptions::PyMemoryError::new_err(m)),
        CombineError::Engine(e) => Err(to_py_err(e)),
    }
}

/// A vitalStats result: "computed", "rejected" (a framing diagnostic) or
/// "no-stats" (the reference's message); call failures raise.
fn stats_to_py<'py>(
    py: Python<'py>,
    result: Result<(VitalStats, Vec<String>), VitalStatsError>,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("status", "computed")?;
    out.set_item("total_base_pairs", py.None())?;
    out.set_item("number_contigs", py.None())?;
    out.set_item("number_scaffolds", py.None())?;
    out.set_item("contig_nx", py.None())?;
    out.set_item("scaffold_nx", py.None())?;
    out.set_item("gc_hundredths", py.None())?;
    out.set_item("warnings", PyList::empty(py))?;
    out.set_item("message", py.None())?;
    out.set_item("diagnostic", py.None())?;
    match result {
        Ok((v, warnings)) => {
            out.set_item("total_base_pairs", v.total_base_pairs)?;
            out.set_item("number_contigs", v.number_contigs)?;
            out.set_item("number_scaffolds", v.number_scaffolds)?;
            out.set_item("contig_nx", v.contig_nx.map(|x| x.to_vec()))?;
            out.set_item("scaffold_nx", v.scaffold_nx.to_vec())?;
            out.set_item("gc_hundredths", v.gc_hundredths)?;
            out.set_item("warnings", warnings)?;
        }
        Err(VitalStatsError::Framing(d)) => {
            out.set_item("status", "rejected")?;
            out.set_item("diagnostic", diagnostic_to_py(py, &d)?)?;
        }
        Err(VitalStatsError::Data(m)) => {
            out.set_item("status", "no-stats")?;
            out.set_item("message", m)?;
        }
        Err(VitalStatsError::Engine(e)) => return Err(to_py_err(e)),
        // Memory that ran out is the host's condition, not the file's
        // (natively only an allocation that failed, which before aborted).
        Err(VitalStatsError::OutOfMemory(m)) => {
            return Err(pyo3::exceptions::PyMemoryError::new_err(m));
        }
    }
    Ok(out)
}

fn header_report_to_py<'py>(
    py: Python<'py>,
    result: Result<HeaderReport, HeaderReportError>,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("status", "report")?;
    out.set_item("report", py.None())?;
    out.set_item("inexact", PyList::empty(py))?;
    out.set_item("raised", py.None())?;
    out.set_item("diagnostic", py.None())?;
    out.set_item("reference_raises", py.None())?;
    match result {
        Ok(r) => {
            if let Some((kind, message)) = &r.reference_raises {
                let raised = PyDict::new(py);
                raised.set_item("type", kind)?;
                raised.set_item("message", message)?;
                out.set_item("reference_raises", raised)?;
            }
            let report = PyDict::new(py);
            report.set_item("present", r.present)?;
            report.set_item("header_type", r.header_type.as_deref())?;
            for (key, check) in [
                ("placement", &r.placement),
                ("yaml", &r.yaml),
                ("checksum", &r.checksum),
                ("schema", &r.schema),
                ("genome_link", &r.genome_link),
            ] {
                let item = PyDict::new(py);
                item.set_item("ok", check.ok)?;
                item.set_item("message", &check.message)?;
                report.set_item(key, item)?;
            }
            report.set_item("genome_match", r.genome_match.map(GenomeMatch::as_str))?;
            report.set_item("genome_detail", &r.genome_detail)?;
            report.set_item("warnings", &r.warnings)?;
            out.set_item("report", report)?;
            out.set_item("inexact", r.inexact.to_vec())?;
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out.set_item("status", "raised")?;
            let raised = PyDict::new(py);
            raised.set_item("type", python_type)?;
            raised.set_item("message", message)?;
            raised.set_item("exact", message_exact)?;
            out.set_item("raised", raised)?;
        }
        Err(HeaderReportError::Limit(d)) => {
            out.set_item("status", "limit")?;
            out.set_item("diagnostic", diagnostic_to_py(py, &d)?)?;
        }
        Err(HeaderReportError::Engine(e)) => return Err(to_py_err(e)),
    }
    Ok(out)
}

/// A Python object from a new reference, or the error Python set
/// (`MemoryError` when memory ran out) instead of a panic.
fn owned<'py>(py: Python<'py>, ptr: *mut pyo3::ffi::PyObject) -> PyResult<Bound<'py, PyAny>> {
    // SAFETY: `ptr` is a new reference or NULL with a Python error set.
    unsafe { Bound::from_owned_ptr_or_err(py, ptr) }
}

/// A `bytes` copy of `data`, fallibly: memory that runs out raises
/// `MemoryError` (possibly with an empty message) rather than panicking.
fn py_bytes<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyAny>> {
    let len = pyo3::ffi::Py_ssize_t::try_from(data.len()).map_err(|_| {
        pyo3::exceptions::PyMemoryError::new_err("too many bytes for a bytes object")
    })?;
    // SAFETY: `data` is valid for `len` bytes; PyBytes_FromStringAndSize
    // copies them and returns a new reference or NULL with an error set.
    owned(py, unsafe {
        pyo3::ffi::PyBytes_FromStringAndSize(data.as_ptr().cast(), len)
    })
}

/// A `str`, fallibly.
fn py_text<'py>(py: Python<'py>, text: &str) -> PyResult<Bound<'py, PyAny>> {
    Ok(PyString::from_bytes(py, text.as_bytes())?.into_any())
}

/// A `list` of `items`, each converted (and dropped) in turn, fallibly: a
/// conversion that runs out of memory raises `MemoryError` rather than
/// panicking, and what was converted already is freed.
fn py_list<'py, T>(
    py: Python<'py>,
    items: Vec<T>,
    convert: impl Fn(Python<'py>, T) -> PyResult<Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let len = pyo3::ffi::Py_ssize_t::try_from(items.len())
        .map_err(|_| pyo3::exceptions::PyMemoryError::new_err("too many items for a list"))?;
    // SAFETY: PyList_New returns a new reference or NULL with an error set.
    let list = owned(py, unsafe { pyo3::ffi::PyList_New(len) })?;
    for (i, item) in items.into_iter().enumerate() {
        let object = convert(py, item)?;
        // SAFETY: `list` is a list of `len` slots and `i < len`;
        // PyList_SetItem steals the reference, also when it fails.
        if unsafe {
            pyo3::ffi::PyList_SetItem(list.as_ptr(), i as pyo3::ffi::Py_ssize_t, object.into_ptr())
        } != 0
        {
            return Err(PyErr::fetch(py));
        }
    }
    Ok(list)
}

/// A SeqCol result: "computed", "rejected" (a framing diagnostic) or
/// "not-utf8" (the reference's message); call failures raise. Every object
/// of a computed collection is created fallibly and the arrays are dropped
/// as they are converted, so memory that runs out here raises
/// `MemoryError`, as it does in the engine. The keys are interned (once,
/// when the module is loaded).
fn seqcol_to_py<'py>(
    py: Python<'py>,
    result: Result<SeqCol, SeqColError>,
) -> PyResult<Bound<'py, PyDict>> {
    // SAFETY: PyDict_New returns a new reference or NULL with an error set.
    let out = owned(py, unsafe { pyo3::ffi::PyDict_New() })?.cast_into::<PyDict>()?;
    let none = || py.None().into_bound(py);
    let empty = || py_list(py, Vec::<u8>::new(), |py, _| Ok(py.None().into_bound(py)));
    out.set_item(intern!(py, "status"), intern!(py, "computed"))?;
    out.set_item(intern!(py, "digest"), none())?;
    out.set_item(intern!(py, "level1"), none())?;
    out.set_item(intern!(py, "names"), empty()?)?;
    out.set_item(intern!(py, "lengths"), empty()?)?;
    out.set_item(intern!(py, "sequences"), empty()?)?;
    out.set_item(intern!(py, "warnings"), empty()?)?;
    out.set_item(intern!(py, "message"), none())?;
    out.set_item(intern!(py, "diagnostic"), none())?;
    match result {
        Ok(c) => {
            let level1 = c.level1();
            out.set_item(intern!(py, "digest"), py_text(py, &level1.digest())?)?;
            // SAFETY: as above.
            let l1 = owned(py, unsafe { pyo3::ffi::PyDict_New() })?.cast_into::<PyDict>()?;
            l1.set_item(intern!(py, "names"), py_text(py, &level1.names)?)?;
            l1.set_item(intern!(py, "lengths"), py_text(py, &level1.lengths)?)?;
            l1.set_item(intern!(py, "sequences"), py_text(py, &level1.sequences)?)?;
            out.set_item(intern!(py, "level1"), l1)?;
            let SeqCol {
                names,
                lengths,
                sequences,
                warnings,
            } = c;
            let text = |py, s: String| py_text(py, &s);
            out.set_item(intern!(py, "names"), py_list(py, names, text)?)?;
            out.set_item(intern!(py, "sequences"), py_list(py, sequences, text)?)?;
            out.set_item(
                intern!(py, "lengths"),
                py_list(py, lengths, |py, n: u64| {
                    // SAFETY: a new reference or NULL with an error set.
                    owned(py, unsafe { pyo3::ffi::PyLong_FromUnsignedLongLong(n) })
                })?,
            )?;
            out.set_item(intern!(py, "warnings"), py_list(py, warnings, text)?)?;
        }
        Err(SeqColError::Framing(d) | SeqColError::Limit(d)) => {
            out.set_item(intern!(py, "status"), intern!(py, "rejected"))?;
            out.set_item(intern!(py, "diagnostic"), diagnostic_to_py(py, &d)?)?;
        }
        Err(SeqColError::Data(m)) => {
            out.set_item(intern!(py, "status"), intern!(py, "not-utf8"))?;
            out.set_item(intern!(py, "message"), py_text(py, &m)?)?;
        }
        // Running out of memory is the host's condition, not the file's.
        Err(SeqColError::OutOfMemory(m)) => {
            return Err(pyo3::exceptions::PyMemoryError::new_err(m));
        }
        Err(SeqColError::Engine(e)) => return Err(to_py_err(e)),
    }
    Ok(out)
}

fn raised_to_py<'py>(
    py: Python<'py>,
    python_type: &str,
    message: &str,
    exact: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let raised = PyDict::new(py);
    raised.set_item("type", python_type)?;
    raised.set_item("message", message)?;
    raised.set_item("exact", exact)?;
    Ok(raised)
}

/// A genomeReference result: "report", "raised" or "limit"; call failures
/// raise.
fn genome_reference_to_py<'py>(
    py: Python<'py>,
    result: Result<GenomeReferenceResult, HeaderReportError>,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("status", "report")?;
    out.set_item("match", py.None())?;
    out.set_item("detail", py.None())?;
    out.set_item("matched", PyList::empty(py))?;
    out.set_item("raised", py.None())?;
    out.set_item("diagnostic", py.None())?;
    match result {
        Ok(r) => {
            out.set_item("match", r.status.as_str())?;
            out.set_item("detail", &r.detail)?;
            out.set_item("matched", &r.matched)?;
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out.set_item("status", "raised")?;
            out.set_item(
                "raised",
                raised_to_py(py, &python_type, &message, message_exact)?,
            )?;
        }
        Err(HeaderReportError::Limit(d)) => {
            out.set_item("status", "limit")?;
            out.set_item("diagnostic", diagnostic_to_py(py, &d)?)?;
        }
        Err(HeaderReportError::Engine(e)) => return Err(to_py_err(e)),
    }
    Ok(out)
}

fn rules_to_py<'py>(
    py: Python<'py>,
    rules: &BTreeMap<String, RuleEvidence>,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    for (name, evidence) in rules {
        let item = PyDict::new(py);
        item.set_item("status", evidence.status.as_str())?;
        item.set_item("reason", &evidence.reason)?;
        out.set_item(name, item)?;
    }
    Ok(out)
}

/// An FHGM result: "report", "lane", "raised" or "limit"; call failures
/// raise. The report's keys are Tools-Python `FHGMReport`'s attributes
/// (`contract` as compact JSON text, in the reference's key order), plus
/// `warnings` and `lines`.
fn fhgm_to_py<'py>(
    py: Python<'py>,
    result: Result<FhgmReport, FhgmError>,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("status", "report")?;
    out.set_item("report", py.None())?;
    out.set_item("inexact", PyList::empty(py))?;
    out.set_item("divergences", PyList::empty(py))?;
    out.set_item("message", py.None())?;
    out.set_item("raised", py.None())?;
    out.set_item("diagnostic", py.None())?;
    match result {
        Ok(r) => {
            let report = PyDict::new(py);
            report.set_item("label", &r.label)?;
            report.set_item("contract", r.contract.to_string())?;
            report.set_item("model", r.model.as_str())?;
            report.set_item("header", r.header.as_str())?;
            report.set_item("checksum", r.checksum.as_str())?;
            report.set_item("feature", r.feature.as_str())?;
            report.set_item("feature_reason", &r.feature_reason)?;
            report.set_item("rule", r.rule.as_deref())?;
            report.set_item("reason", r.reason.as_deref())?;
            report.set_item("base", r.base.as_deref())?;
            report.set_item("base_sha256", r.base_sha256.as_deref())?;
            report.set_item("records", r.records)?;
            let pointers = PyList::empty(py);
            for p in &r.pointers {
                let item = PyDict::new(py);
                item.set_item("modelId", &p.model_id)?;
                item.set_item("verdict", &p.verdict)?;
                item.set_item("detail", &p.detail)?;
                pointers.append(item)?;
            }
            report.set_item("pointers", pointers)?;
            report.set_item("history", r.history)?;
            report.set_item("disclosure", r.disclosure.as_deref())?;
            report.set_item("rules", rules_to_py(py, &r.rules)?)?;
            let snapshots = PyList::empty(py);
            for s in &r.snapshots {
                let item = PyDict::new(py);
                item.set_item("subject", &s.subject)?;
                item.set_item("rules", rules_to_py(py, &s.rules)?)?;
                snapshots.append(item)?;
            }
            report.set_item("snapshots", snapshots)?;
            report.set_item("warnings", &r.warnings)?;
            report.set_item("lines", r.lines())?;
            out.set_item("report", report)?;
            out.set_item("inexact", r.inexact.to_vec())?;
            out.set_item("divergences", r.divergences.to_vec())?;
        }
        Err(FhgmError::Lane(message)) => {
            out.set_item("status", "lane")?;
            out.set_item("message", message)?;
        }
        Err(FhgmError::Raised {
            python_type,
            message,
            message_exact,
            divergences,
        }) => {
            out.set_item("status", "raised")?;
            out.set_item(
                "raised",
                raised_to_py(py, &python_type, &message, message_exact)?,
            )?;
            out.set_item("divergences", divergences.to_vec())?;
        }
        Err(FhgmError::Limit(d)) => {
            out.set_item("status", "limit")?;
            out.set_item("diagnostic", diagnostic_to_py(py, &d)?)?;
        }
        Err(FhgmError::Engine(e)) => return Err(to_py_err(e)),
    }
    Ok(out)
}

/// The reference reader's view of a parent: `status` (`read`, `unread`,
/// `raised` or `limit`) and its fields, each None where it does not apply.
fn reference_to_py<'py>(
    py: Python<'py>,
    view: &ReferenceParent,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    for key in [
        "checksum",
        "header_type",
        "metadata",
        "reason",
        "type",
        "message",
        "exact",
        "diagnostic",
    ] {
        out.set_item(key, py.None())?;
    }
    match view {
        ReferenceParent::Read {
            checksum,
            header_type,
            metadata,
        } => {
            out.set_item("status", "read")?;
            out.set_item("checksum", checksum)?;
            out.set_item("header_type", header_type.as_deref())?;
            out.set_item("metadata", value_to_py(py, metadata, exact_decimals)?)?;
        }
        ReferenceParent::Unread {
            reason,
            reason_exact,
        } => {
            out.set_item("status", "unread")?;
            out.set_item("reason", reason)?;
            out.set_item("exact", *reason_exact)?;
        }
        ReferenceParent::Raised {
            python_type,
            message,
            message_exact,
        } => {
            out.set_item("status", "raised")?;
            out.set_item("type", python_type)?;
            out.set_item("message", message)?;
            out.set_item("exact", *message_exact)?;
        }
        ReferenceParent::Limit(d) => {
            out.set_item("status", "limit")?;
            out.set_item("diagnostic", diagnostic_to_py(py, d)?)?;
        }
    }
    Ok(out)
}

fn parentlinks_to_py<'py>(
    py: Python<'py>,
    report: &ParentLinkReport,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("status", report.status.as_str())?;
    out.set_item("require_all", report.require_all)?;
    let claims = PyList::empty(py);
    for claim in &report.claims {
        let item = PyDict::new(py);
        item.set_item("index", claim.index)?;
        // Empty claim text (an incomplete claim) is None, as the C ABI
        // reports it absent (FH_E_RANGE).
        let text = |t: &str| (!t.is_empty()).then(|| t.to_owned());
        item.set_item("header_type", text(&claim.header_type))?;
        item.set_item("checksum", text(&claim.checksum))?;
        item.set_item("relationship", claim.relationship.as_deref())?;
        let (verdict, reason, parents): (&str, Option<&str>, &[usize]) = match &claim.verdict {
            ClaimVerdict::CheckedPass { parents } => ("checked-pass", None, parents),
            ClaimVerdict::CheckedFail { compared } => ("checked-fail", None, compared),
            ClaimVerdict::NotChecked { reason } => match reason {
                NotCheckedReason::NoSuppliedParentOfType { .. } => {
                    ("not-checked", Some("no-supplied-parent-of-type"), &[])
                }
                NotCheckedReason::NoReadableParentOfType { unreadable, .. } => (
                    "not-checked",
                    Some("no-readable-parent-of-type"),
                    unreadable,
                ),
                NotCheckedReason::IncompleteClaim => ("not-checked", Some("incomplete-claim"), &[]),
            },
        };
        item.set_item("verdict", verdict)?;
        item.set_item("reason", reason)?;
        item.set_item("parents", parents.to_vec())?;
        claims.append(item)?;
    }
    out.set_item("claims", claims)?;
    let parents = PyList::empty(py);
    for row in &report.parents {
        let item = PyDict::new(py);
        item.set_item("label", &row.label)?;
        item.set_item("disposition", row.disposition.as_str())?;
        let (code, message) = match &row.disposition {
            ParentDisposition::Unchecked { code, message } => {
                (Some(code.as_str()), Some(message.as_str()))
            }
            _ => (None, None),
        };
        item.set_item("code", code)?;
        item.set_item("message", message)?;
        item.set_item("report", report_to_py(py, &row.report, exact_decimals)?)?;
        item.set_item(
            "reference",
            reference_to_py(py, &row.reference, exact_decimals)?,
        )?;
        parents.append(item)?;
    }
    out.set_item("parents", parents)?;
    out.set_item(
        "target",
        report_to_py(py, &report.target_report, exact_decimals)?,
    )?;
    let diagnostics = PyList::empty(py);
    for (d, parent) in report.diagnostics.iter().zip(&report.diagnostic_parents) {
        let item = diagnostic_to_py(py, d)?;
        item.set_item("parent", *parent)?;
        diagnostics.append(item)?;
    }
    out.set_item("diagnostics", diagnostics)?;
    out.set_item("notices", report.notices.clone())?;
    Ok(out)
}

fn report_to_py<'py>(
    py: Python<'py>,
    report: &Report,
    exact_decimals: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("outcome", report.outcome.as_str())?;
    out.set_item("container", report.container.as_str())?;
    let layers = PyList::empty(py);
    for layer in Layer::ALL {
        let r = report.layer(layer);
        layers.append((
            layer.as_str(),
            r.status.as_str(),
            r.not_run_reason.as_ref().map(|x| x.to_string()),
        ))?;
    }
    out.set_item("layers", layers)?;
    let diagnostics = PyList::empty(py);
    for d in &report.diagnostics {
        diagnostics.append(diagnostic_to_py(py, d)?)?;
    }
    out.set_item("diagnostics", diagnostics)?;
    match &report.selection {
        Some(s) => {
            let item = PyDict::new(py);
            item.set_item("header_type", &s.header_type)?;
            item.set_item("release", &s.release)?;
            item.set_item("schema_file", &s.schema_file)?;
            item.set_item("schema_sha256", &s.schema_sha256)?;
            item.set_item("rule", s.rule)?;
            item.set_item("draft", s.draft)?;
            out.set_item("selection", item)?;
        }
        None => out.set_item("selection", py.None())?,
    }
    match &report.checksum {
        Some(c) => {
            let item = PyDict::new(py);
            item.set_item("stated", c.stated.as_deref())?;
            item.set_item("computed", c.computed.as_deref())?;
            item.set_item("matches", c.matches)?;
            item.set_item("covered_bytes", c.covered_bytes)?;
            out.set_item("checksum", item)?;
        }
        None => out.set_item("checksum", py.None())?,
    }
    match &report.metadata {
        Some(m) => out.set_item("metadata", value_to_py(py, m, exact_decimals)?)?,
        None => out.set_item("metadata", py.None())?,
    }
    out.set_item("provenance", provenance_to_py(py, &report.provenance)?)?;
    Ok(out)
}

fn provenance_to_py<'py>(
    py: Python<'py>,
    p: &fair_bioheaders_tools::Provenance,
) -> PyResult<Bound<'py, PyDict>> {
    let item = PyDict::new(py);
    item.set_item("engine_version", &p.engine_version)?;
    item.set_item("abi_version", &p.abi_version)?;
    item.set_item("bundle_id", &p.bundle_id)?;
    item.set_item("bundle_manifest_sha256", &p.bundle_manifest_sha256)?;
    item.set_item("spec_commit", &p.spec_commit)?;
    item.set_item("profile_id", &p.profile_id)?;
    item.set_item("profile_sha256", &p.profile_sha256)?;
    let limits = PyDict::new(py);
    for (kind, value, raised) in &p.limits_applied {
        limits.set_item(kind, (value, raised))?;
    }
    item.set_item("limits_applied", limits)?;
    Ok(item)
}

fn export_provenance_to_py<'py>(
    py: Python<'py>,
    p: &fair_bioheaders_tools::export::ExportProvenance,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("source_sha256", &p.source_sha256)?;
    out.set_item("contract_sha256", &p.contract_sha256)?;
    out.set_item("family", p.family)?;
    out.set_item("contract", &p.contract)?;
    out.set_item("contract_id", p.contract_id.clone())?;
    out.set_item("format", &p.format)?;
    out.set_item("engine", provenance_to_py(py, &p.engine)?)?;
    Ok(out)
}

fn loss_to_py<'py>(
    py: Python<'py>,
    l: &fair_bioheaders_tools::export::Loss,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("path", &l.path)?;
    out.set_item("kind", l.kind)?;
    out.set_item("detail", &l.detail)?;
    Ok(out)
}

fn record_to_py<'py>(
    py: Python<'py>,
    r: &fair_bioheaders_tools::microdata::Record<'_>,
) -> PyResult<Bound<'py, PyDict>> {
    // Return the selected contract id, contract reference and metadata keys;
    // the full record value is carried by the engine's document bytes.
    let out = PyDict::new(py);
    out.set_item("family", r.family.name())?;
    out.set_item("contract", &r.contract)?;
    out.set_item("contract_id", r.schema.get("$id").and_then(|v| v.as_str()))?;
    // The record value is carried by the document bytes; expose its
    // top-level keys for quick inspection.
    let keys: Vec<&str> = match &r.value {
        fair_bioheaders_tools::Value::Object(items) => {
            items.iter().map(|(k, _)| k.as_str()).collect()
        }
        _ => Vec::new(),
    };
    out.set_item("value_keys", keys)?;
    Ok(out)
}

/// An immutable engine; safe to share between threads.
#[pyclass(
    frozen,
    module = "fair_bioheaders_tools._native",
    name = "NativeEngine"
)]
struct NativeEngine {
    engine: Engine,
    exact_decimals: bool,
}

#[pymethods]
impl NativeEngine {
    #[new]
    #[pyo3(signature = (profile = "family-1", limits = None, raise_limits = None, draft_lanes = Vec::new(), exact_decimals = false))]
    fn new(
        py: Python<'_>,
        profile: &str,
        limits: Option<Vec<(String, u64)>>,
        raise_limits: Option<Vec<(String, u64)>>,
        draft_lanes: Vec<String>,
        exact_decimals: bool,
    ) -> PyResult<Self> {
        let mut builder = EngineBuilder::new().profile(profile);
        for (name, value) in limits.unwrap_or_default() {
            builder = builder.limit(limit_kind(&name)?, value);
        }
        for (name, value) in raise_limits.unwrap_or_default() {
            builder = builder.raise_limit(limit_kind(&name)?, value);
        }
        for lane in &draft_lanes {
            builder = builder.draft_lane(lane);
        }
        let engine = py.detach(|| builder.build()).map_err(to_py_err)?;
        Ok(NativeEngine {
            engine,
            exact_decimals,
        })
    }

    /// Read an in-memory input (bytes are not copied for `bytes` objects).
    fn verify_bytes<'py>(
        &self,
        py: Python<'py>,
        operation_name: &str,
        container_name: &str,
        data: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let op = read_op(operation_name)?;
        let c = container(container_name)?;
        let run = |slice: &[u8]| match op {
            ReadOp::Op(op) => self.engine.verify_bytes(op, c, slice),
            ReadOp::ValidateWhole => self.engine.validate_whole(c, InputSource::Bytes(slice)),
        };
        let report = if let Ok(bytes) = data.cast::<PyBytes>() {
            let slice: &[u8] = bytes.as_bytes();
            py.detach(|| run(slice))
        } else {
            let owned: Vec<u8> = data.extract()?;
            py.detach(|| run(&owned))
        }
        .map_err(to_py_err)?;
        report_to_py(py, &report, self.exact_decimals)
    }

    /// Read a file by path.
    fn verify_path<'py>(
        &self,
        py: Python<'py>,
        operation_name: &str,
        container_name: &str,
        path: std::path::PathBuf,
    ) -> PyResult<Bound<'py, PyDict>> {
        let op = read_op(operation_name)?;
        let c = container(container_name)?;
        let report = py
            .detach(|| match op {
                ReadOp::Op(op) => self.engine.verify_path(op, c, &path),
                // Opened and read as Verify reads it (any file: a FIFO or
                // /dev/stdin to its end; a directory's read error).
                ReadOp::ValidateWhole => self.engine.validate_whole_path(c, &path),
            })
            .map_err(to_py_err)?;
        report_to_py(py, &report, self.exact_decimals)
    }

    /// Strip the header block from an in-memory input, all-or-nothing.
    /// Memory that runs out holding the payload raises `MemoryError` (a
    /// condition of the machine, not a verdict), not an abort.
    fn strip_bytes<'py>(
        &self,
        py: Python<'py>,
        container_name: &str,
        data: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let c = container(container_name)?;
        let result = if let Ok(bytes) = data.cast::<PyBytes>() {
            let slice: &[u8] = bytes.as_bytes();
            py.detach(|| self.engine.try_strip_bytes(c, slice))
        } else {
            let owned: Vec<u8> = data.extract()?;
            py.detach(|| self.engine.try_strip_bytes(c, &owned))
        };
        let result = match result {
            Ok((payload, summary)) => Ok((Some(payload), summary)),
            Err(StripBytesError::Strip(e)) => Err(e),
            Err(StripBytesError::OutOfMemory(m)) => {
                return Err(pyo3::exceptions::PyMemoryError::new_err(m));
            }
        };
        strip_to_py(py, result, false)
    }

    /// Strip a file, streaming. With `output`, the plain payload replaces
    /// that path all-or-nothing (temporary file plus rename; nothing is left
    /// on rejection or failure; the input itself, through any link, and a
    /// directory input are refused). Without it, the payload is returned,
    /// buffered whole in memory. Engine work runs detached.
    #[pyo3(signature = (container_name, source, output = None))]
    fn strip_path<'py>(
        &self,
        py: Python<'py>,
        container_name: &str,
        source: std::path::PathBuf,
        output: Option<std::path::PathBuf>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let c = container(container_name)?;
        let result = py.detach(|| -> Result<_, StripError> {
            match &output {
                Some(target) => Ok((None, self.engine.strip_path(c, &source, target)?)),
                None => {
                    if c.as_str().starts_with("metadata") {
                        return Err(StripError::Engine(EngineError::InvalidArgument {
                            message: format!(
                                "container {} has no FAIR-bioHeaders header block to strip",
                                c.as_str()
                            ),
                        }));
                    }
                    let reader = std::fs::File::open(&source)
                        .map_err(|e| EngineError::io_at(&source, &e))?;
                    let mut sink = Vec::new();
                    let summary = self.engine.strip_reader(c, reader, &mut sink)?;
                    Ok((Some(sink), summary))
                }
            }
        });
        strip_to_py(py, result, output.is_some())
    }

    /// Strip from a binary file object, streaming to a writable binary file
    /// object (or returning the payload when `writer` is None). The
    /// interpreter stays attached throughout (each read and write calls into
    /// Python).
    #[pyo3(signature = (container_name, reader, writer = None))]
    fn strip_stream<'py>(
        &self,
        py: Python<'py>,
        container_name: &str,
        reader: &Bound<'py, PyAny>,
        writer: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let c = container(container_name)?;
        let error = std::cell::RefCell::new(None);
        let source = PyReader {
            obj: reader,
            error: &error,
        };
        let result = match writer {
            Some(obj) => {
                let sink = PyWriter { obj, error: &error };
                self.engine
                    .strip_reader(c, source, sink)
                    .map(|summary| (None, summary))
            }
            None => {
                let mut sink = Vec::new();
                self.engine
                    .strip_reader(c, source, &mut sink)
                    .map(|summary| (Some(sink), summary))
            }
        };
        if let Some(e) = error.into_inner() {
            return Err(e);
        }
        strip_to_py(py, result, writer.is_some())
    }

    /// Verify `derivedFrom` parent links (C3). `parents` holds
    /// `(label, data, container)` tuples. `bytes` data is borrowed without a
    /// copy (the Python shim turns every other buffer into `bytes` with one
    /// copy first); a `str` target or parent data is a path (ABI 0.6), which
    /// the engine reads in chunks, never whole. Engine work runs detached.
    #[pyo3(signature = (target, parents, require_all = false, target_container = "auto"))]
    fn verify_parent_links<'py>(
        &self,
        py: Python<'py>,
        target: &Bound<'py, PyAny>,
        parents: Vec<(String, Bound<'py, PyAny>, String)>,
        require_all: bool,
        target_container: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let opts = ParentLinkOptions {
            require_all,
            target_container: container(target_container)?,
        };
        let inputs: Vec<Input<'py>> = std::iter::once(target)
            .chain(parents.iter().map(|(_, d, _)| d))
            .map(Input::of)
            .collect::<PyResult<_>>()?;
        let mut containers = Vec::with_capacity(parents.len());
        for (_, _, c) in &parents {
            containers.push(container(c)?);
        }
        let sources: Vec<ParentSource<'_>> = parents
            .iter()
            .zip(&containers)
            .zip(&inputs[1..])
            .map(|(((label, _, _), c), input)| ParentSource {
                label,
                container: *c,
                source: input.source(),
            })
            .collect();
        let target_source = inputs[0].source();
        let report = py
            .detach(|| {
                self.engine
                    .verify_parent_links_sources(target_source, &sources, &opts)
            })
            .map_err(to_py_err)?;
        parentlinks_to_py(py, &report, self.exact_decimals)
    }

    /// Combine in memory (`Engine::combine_bytes`): metadata and sequence
    /// buffers; the output is returned. `bytes` are borrowed without a copy.
    fn combine_bytes<'py>(
        &self,
        py: Python<'py>,
        metadata_container: &str,
        metadata: &Bound<'py, PyAny>,
        container_name: &str,
        sequence: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let mc = explicit_container(metadata_container, "the metadata container")?;
        let sc = sequence_container(container_name)?;
        let meta = Buffer::of(metadata)?;
        let seq = Buffer::of(sequence)?;
        let (m, s) = (meta.slice(), seq.slice());
        let result = py.detach(|| self.engine.combine_bytes(m, mc, s, sc));
        match result {
            Ok(c) => written_to_py(
                py,
                Some(&c.output),
                &c.header_type,
                Some(&c.checksum),
                c.output.len() as u64,
                &c.warnings,
            ),
            Err(e) => rejected_to_py(py, e),
        }
    }

    /// Combine a sequence file, reading it twice (SHA-512/256 once). The
    /// metadata is `bytes` or a path (read streaming; also refused as the
    /// output). With `output`, the result uses `Engine::combine_path`:
    /// regular outputs are replaced only on success, and non-regular outputs
    /// are written in place. Without `output`, it is returned in memory.
    #[pyo3(signature = (metadata_container, metadata, container_name, sequence, output = None))]
    fn combine_path<'py>(
        &self,
        py: Python<'py>,
        metadata_container: &str,
        metadata: &Bound<'py, PyAny>,
        container_name: &str,
        sequence: std::path::PathBuf,
        output: Option<std::path::PathBuf>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let mc = explicit_container(metadata_container, "the metadata container")?;
        let sc = sequence_container(container_name)?;
        let source = Metadata::of(metadata)?;
        let result = py.detach(|| -> Result<_, CombineError> {
            let record = source.read(&self.engine, mc)?;
            match &output {
                Some(target) => {
                    let inputs: Vec<&std::path::Path> = source.path().into_iter().collect();
                    let s = self
                        .engine
                        .combine_path(&record, &sequence, sc, target, &inputs)?;
                    Ok((None, s))
                }
                None => {
                    let mut sink = Vec::new();
                    let s = self
                        .engine
                        .combine_path_writer(&record, &sequence, sc, &mut sink)?;
                    Ok((Some(sink), s))
                }
            }
        });
        match result {
            Ok((out, s)) => written_to_py(
                py,
                out.as_deref(),
                &s.header_type,
                Some(&s.checksum),
                s.output_bytes,
                &s.warnings,
            ),
            Err(e) => rejected_to_py(py, e),
        }
    }

    /// Combine a sequence file into a writable binary file object
    /// (`Engine::combine_path_writer`): nothing is written until the first
    /// read has produced and validated the header. The interpreter stays
    /// attached for the whole call, both reads included (each write calls
    /// into Python); use `combine_path` with an output path to run detached.
    fn combine_stream<'py>(
        &self,
        py: Python<'py>,
        metadata_container: &str,
        metadata: &Bound<'py, PyAny>,
        container_name: &str,
        sequence: std::path::PathBuf,
        writer: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let mc = explicit_container(metadata_container, "the metadata container")?;
        let sc = sequence_container(container_name)?;
        let source = Metadata::of(metadata)?;
        let record = match py.detach(|| source.read(&self.engine, mc)) {
            Ok(r) => r,
            Err(e) => return rejected_to_py(py, e),
        };
        let error = std::cell::RefCell::new(None);
        let mut sink = PyWriter {
            obj: writer,
            error: &error,
        };
        let result = self
            .engine
            .combine_path_writer(&record, &sequence, sc, &mut sink);
        if let Some(e) = error.into_inner() {
            return Err(e);
        }
        match result {
            Ok(s) => written_to_py(
                py,
                None,
                &s.header_type,
                Some(&s.checksum),
                s.output_bytes,
                &s.warnings,
            ),
            Err(e) => rejected_to_py(py, e),
        }
    }

    /// Convert in memory (`Engine::convert_bytes`).
    fn convert_bytes<'py>(
        &self,
        py: Python<'py>,
        from_container: &str,
        data: &Bound<'py, PyAny>,
        to_container: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let from = explicit_container(from_container, "the input container")?;
        let to = explicit_container(to_container, "the output container")?;
        let input = Buffer::of(data)?;
        let slice = input.slice();
        match py.detach(|| self.engine.convert_bytes(slice, from, to)) {
            Ok(c) => written_to_py(
                py,
                Some(&c.output),
                &c.header_type,
                None,
                c.output.len() as u64,
                &c.warnings,
            ),
            Err(e) => rejected_to_py(py, e),
        }
    }

    /// vitalStats of a FASTA buffer (`Engine::vital_stats_bytes`).
    fn vital_stats_bytes<'py>(
        &self,
        py: Python<'py>,
        data: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let input = Buffer::of(data)?;
        let slice = input.slice();
        let result = py.detach(|| self.engine.vital_stats_bytes(slice));
        stats_to_py(py, result)
    }

    /// vitalStats of a FASTA file, streamed.
    fn vital_stats_path<'py>(
        &self,
        py: Python<'py>,
        path: std::path::PathBuf,
    ) -> PyResult<Bound<'py, PyDict>> {
        let result = py.detach(|| {
            let file = std::fs::File::open(&path)
                .map_err(|e| VitalStatsError::Engine(EngineError::io_at(&path, &e)))?;
            self.engine.vital_stats_reader(file)
        });
        stats_to_py(py, result)
    }

    /// vitalStats from a readable binary file object (the interpreter stays
    /// attached; each read calls into Python).
    fn vital_stats_stream<'py>(
        &self,
        py: Python<'py>,
        reader: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let error = std::cell::RefCell::new(None);
        let source = PyReader {
            obj: reader,
            error: &error,
        };
        let result = self.engine.vital_stats_reader(source);
        if let Some(e) = error.into_inner() {
            return Err(e);
        }
        stats_to_py(py, result)
    }

    /// The FHGFF3 header report of a GFF3 buffer (`Engine::gff3_header_report`).
    /// `genome` is None or `(label, container, buffer)`, with `container`
    /// None for a name the reference does not read.
    #[pyo3(signature = (label, data, genome=None))]
    fn gff3_header_report<'py>(
        &self,
        py: Python<'py>,
        label: &str,
        data: &Bound<'py, PyAny>,
        genome: Option<(String, Option<String>, Bound<'py, PyAny>)>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let input = Buffer::of(data)?;
        let genome_buffer = match &genome {
            Some((_, _, buffer)) => Some(Buffer::of(buffer)?),
            None => None,
        };
        let genome_container = match &genome {
            Some((_, Some(name), _)) => Some(sequence_container(name)?),
            _ => None,
        };
        let slice = input.slice();
        let genome_input = match (&genome, &genome_buffer) {
            (Some((glabel, _, _)), Some(buffer)) => Some(GenomeInput {
                label: glabel.as_str(),
                container: genome_container,
                bytes: buffer.slice(),
            }),
            _ => None,
        };
        let result = py.detach(|| self.engine.gff3_header_report(label, slice, genome_input));
        header_report_to_py(py, result)
    }

    #[pyo3(signature = (text, family, format = "yaml"))]
    fn microdata_export<'py>(
        &self,
        py: Python<'py>,
        text: &str,
        family: &str,
        format: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let fam = export_family(family)?;
        let fmt = export_format(format)?;
        let result = py.detach(|| {
            self.engine.microdata_export_family(
                text,
                fam,
                fmt,
                &fair_bioheaders_tools::microdata::Limits::default(),
            )
        });
        match result {
            Ok(e) => {
                let out = PyDict::new(py);
                out.set_item("status", "exported")?;
                out.set_item("document", PyBytes::new(py, &e.document))?;
                out.set_item(
                    "document_text",
                    String::from_utf8_lossy(&e.document).to_string(),
                )?;
                out.set_item("record", record_to_py(py, &e.record)?)?;
                let wlist = PyList::empty(py);
                for w in &e.warnings {
                    let d = PyDict::new(py);
                    d.set_item("code", &w.code)?;
                    d.set_item("message", &w.message)?;
                    wlist.append(d)?;
                }
                out.set_item("warnings", wlist)?;
                let llist = PyList::empty(py);
                for l in &e.losses {
                    llist.append(loss_to_py(py, l)?)?;
                }
                out.set_item("losses", llist)?;
                out.set_item("provenance", export_provenance_to_py(py, &e.provenance)?)?;
                Ok(out)
            }
            Err(e) => Err(to_py_err_export(e)),
        }
    }

    #[pyo3(signature = (text, family, sequence, container))]
    fn microdata_embed<'py>(
        &self,
        py: Python<'py>,
        text: &str,
        family: &str,
        sequence: &Bound<'py, PyAny>,
        container: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let fam = export_family(family)?;
        let cont = sequence_container(container)?;
        let seq = Buffer::of(sequence)?;
        let slice = seq.slice();
        let result = py.detach(|| {
            self.engine.microdata_embed_family(
                text,
                fam,
                slice,
                cont,
                &fair_bioheaders_tools::microdata::Limits::default(),
            )
        });
        match result {
            Ok(e) => {
                let out = PyDict::new(py);
                out.set_item("status", "embedded")?;
                let combined = PyDict::new(py);
                combined.set_item("output", PyBytes::new(py, &e.combined.output))?;
                combined.set_item("checksum", &e.combined.checksum)?;
                combined.set_item("header_type", &e.combined.header_type)?;
                let cw = PyList::empty(py);
                for d in &e.combined.warnings {
                    let dd = diagnostic_to_py(py, d)?;
                    cw.append(dd)?;
                }
                combined.set_item("warnings", cw)?;
                out.set_item("combined", combined)?;
                out.set_item("record", record_to_py(py, &e.record)?)?;
                let wlist = PyList::empty(py);
                for w in &e.warnings {
                    let d = PyDict::new(py);
                    d.set_item("code", &w.code)?;
                    d.set_item("message", &w.message)?;
                    wlist.append(d)?;
                }
                out.set_item("warnings", wlist)?;
                let llist = PyList::empty(py);
                for l in &e.losses {
                    llist.append(loss_to_py(py, l)?)?;
                }
                out.set_item("losses", llist)?;
                out.set_item("provenance", export_provenance_to_py(py, &e.provenance)?)?;
                out.set_item("sequence_sha256", &e.sequence_sha256)?;
                Ok(out)
            }
            Err(e) => Err(to_py_err_export(e)),
        }
    }

    /// SeqCol digests of a FASTA buffer (`Engine::seqcol_bytes`).
    fn seqcol_bytes<'py>(
        &self,
        py: Python<'py>,
        data: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let input = Buffer::of(data)?;
        let slice = input.slice();
        let result = py.detach(|| self.engine.seqcol_bytes(slice));
        seqcol_to_py(py, result)
    }

    /// SeqCol digests of a FASTA file, streamed (`Engine::seqcol_reader`).
    fn seqcol_path<'py>(
        &self,
        py: Python<'py>,
        path: std::path::PathBuf,
    ) -> PyResult<Bound<'py, PyDict>> {
        // OSError(errno, strerror, filename) is the subclass for errno
        // (FileNotFoundError, IsADirectoryError, ...), as Python's open()
        // and read() raise, for the open and for any read error.
        let os_error = |e: &std::io::Error| match e.raw_os_error() {
            Some(code) => PyOSError::new_err((
                code,
                e.to_string()
                    .trim_end_matches(&format!(" (os error {code})"))
                    .to_owned(),
                path.clone().into_os_string(),
            )),
            None => PyOSError::new_err(e.to_string()),
        };
        let file = std::fs::File::open(&path).map_err(|e| os_error(&e))?;
        let failure = std::sync::Mutex::new(None);
        let reader = FileReader {
            file,
            failure: &failure,
        };
        let result = py.detach(|| self.engine.seqcol_reader(reader));
        if let Some(e) = failure.into_inner().ok().flatten() {
            return Err(os_error(&e));
        }
        seqcol_to_py(py, result)
    }

    /// SeqCol digests from a readable binary file object (the interpreter
    /// stays attached; each read calls into Python).
    fn seqcol_stream<'py>(
        &self,
        py: Python<'py>,
        reader: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let error = std::cell::RefCell::new(None);
        let source = PyReader {
            obj: reader,
            error: &error,
        };
        let result = self.engine.seqcol_reader(source);
        if let Some(e) = error.into_inner() {
            return Err(e);
        }
        seqcol_to_py(py, result)
    }

    /// The `genomeReference` D-08 comparison (`Engine::genome_reference_result`).
    /// `reference` is a JSON document (text or bytes) whose root is the
    /// value; each genome is `(label, container, data)`, `data` a buffer or a `str`
    /// path (ABI 0.6) the engine reads in chunks; `container` one of
    /// 'auto' (from the label, as the reference reads a path), 'fasta',
    /// 'fhp-fasta', 'gfa', 'gff3', or None ("unsupported file type").
    fn genome_reference_result<'py>(
        &self,
        py: Python<'py>,
        reference: &Bound<'py, PyAny>,
        genomes: Vec<(String, Option<String>, Bound<'py, PyAny>)>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let document: Vec<u8> = match reference.extract::<String>() {
            Ok(text) => text.into_bytes(),
            Err(_) => Buffer::of(reference)?.slice().to_vec(),
        };
        let value = match self
            .engine
            .read_document_value(Container::MetadataJson, &document)
        {
            Ok(value) => value,
            Err(HeaderReportError::Engine(e)) => return Err(to_py_err(e)),
            // A reader limit is the comparison's "limit" status, as a genome's.
            Err(limit) => return genome_reference_to_py(py, Err(limit)),
        };
        let buffers = genomes
            .iter()
            .map(|(_, _, b)| Input::of(b))
            .collect::<PyResult<Vec<_>>>()?;
        let containers = genomes
            .iter()
            .map(|(label, name, _)| match name.as_deref() {
                None => Ok(None),
                Some("auto") => Ok(fair_bioheaders_tools::header_report::container_for_name(
                    label,
                )),
                Some(name) => sequence_container(name).map(Some),
            })
            .collect::<PyResult<Vec<_>>>()?;
        let inputs: Vec<GenomeSource<'_>> = genomes
            .iter()
            .zip(&buffers)
            .zip(containers)
            .map(|(((label, _, _), input), container)| GenomeSource {
                label: label.as_str(),
                container,
                source: input.source(),
            })
            .collect();
        let result = py.detach(|| self.engine.genome_reference_result_sources(&value, &inputs));
        genome_reference_to_py(py, result)
    }

    /// FHGM model checks over a carrier's exact bytes
    /// (`Engine::fhgm_check_models`): `contract` 'native' or 'draft'.
    #[pyo3(signature = (data, predecessors, enabled, contract))]
    fn fhgm_check_models<'py>(
        &self,
        py: Python<'py>,
        data: &Bound<'py, PyAny>,
        predecessors: Vec<Bound<'py, PyAny>>,
        enabled: bool,
        contract: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let contract = match contract {
            "native" => FhgmContract::Native,
            "draft" => FhgmContract::Draft,
            other => {
                return Err(PyValueError::new_err(format!(
                    "unknown FHGM contract {other:?} (use 'native' or 'draft')"
                )));
            }
        };
        let input = Buffer::of(data)?;
        let prior = predecessors
            .iter()
            .map(Buffer::of)
            .collect::<PyResult<Vec<_>>>()?;
        let slice = input.slice();
        let views: Vec<&[u8]> = prior.iter().map(Buffer::slice).collect();
        let options = FhgmOptions { enabled, contract };
        let result = py.detach(|| self.engine.fhgm_check_models(slice, &views, options));
        fhgm_to_py(py, result)
    }

    /// A push stream.
    fn stream(&self, operation_name: &str, container_name: &str) -> PyResult<NativeStream> {
        let c = container(container_name)?;
        let verifier = match read_op(operation_name)? {
            ReadOp::Op(op) => self.engine.stream(op, c),
            ReadOp::ValidateWhole => self.engine.validate_whole_stream(c),
        };
        let cancel = verifier.cancel_handle();
        Ok(NativeStream {
            verifier: Mutex::new(Some(verifier)),
            cancel,
            exact_decimals: self.exact_decimals,
        })
    }

    /// Migrate an input held in memory (`Engine::migrate_bytes`,
    /// contracts/migrate.md M2, M3): `(report, output, report_json)`, the
    /// M9 document (`snake_case`), the migrated bytes (`migrated` without
    /// `check_only`) or None, and the document's JSON text unchanged. `operations`, `edits` and `ledger` are each
    /// JSON text or None (M2).
    #[pyo3(signature = (container_name, data, operations, edits, ledger, check_only, label))]
    #[allow(clippy::too_many_arguments)]
    fn migrate_bytes<'py>(
        &self,
        py: Python<'py>,
        container_name: &str,
        data: &Bound<'py, PyAny>,
        operations: Option<&[u8]>,
        edits: Option<&[u8]>,
        ledger: Option<&[u8]>,
        check_only: bool,
        label: Option<String>,
    ) -> PyResult<Bound<'py, PyTuple>> {
        let fail = |e: fair_bioheaders_tools::migrate::MigrateError| {
            migrate::migrate_err(py, &self.engine, &e, self.exact_decimals)
        };
        let c = migrate::container(container_name).map_err(fail)?;
        let input = Buffer::of(data)?;
        let slice = input.slice();
        let result = py.detach(|| {
            let options =
                migrate::options(&self.engine, operations, edits, ledger, check_only, label)?;
            self.engine.migrate_bytes(c, slice, &options)
        });
        let m = result.map_err(fail)?;
        migrate::migrated_to_py(py, &self.engine, m, self.exact_decimals)
    }

    /// Migrate a file (`Engine::migrate_path`, M13.1): `check_paths`, then
    /// two passes in bounded memory; a `migrated` output is written to a
    /// temporary file beside `output`, renamed by the result's `commit`.
    #[pyo3(signature = (container_name, input, output, report, ledgers, patch, operations, edits, ledger, check_only, label))]
    #[allow(clippy::too_many_arguments)]
    fn migrate_path(
        &self,
        py: Python<'_>,
        container_name: &str,
        input: std::path::PathBuf,
        output: Option<std::path::PathBuf>,
        report: Option<std::path::PathBuf>,
        ledgers: Vec<std::path::PathBuf>,
        patch: Option<std::path::PathBuf>,
        operations: Option<&[u8]>,
        edits: Option<&[u8]>,
        ledger: Option<&[u8]>,
        check_only: bool,
        label: Option<String>,
    ) -> PyResult<migrate::NativePathMigration> {
        let fail = |e: fair_bioheaders_tools::migrate::MigrateError| {
            migrate::migrate_err(py, &self.engine, &e, self.exact_decimals)
        };
        let paths = migrate::paths(input, output, report, ledgers, patch).map_err(fail)?;
        let c = migrate::container(container_name).map_err(fail)?;
        let result = py.detach(|| {
            let options =
                migrate::options(&self.engine, operations, edits, ledger, check_only, label)?;
            self.engine.migrate_path(c, &paths, &options)
        });
        let pm = result.map_err(fail)?;
        migrate::NativePathMigration::new(py, &self.engine, pm, check_only, self.exact_decimals)
    }

    /// The ledger (M8, `snake_case`) with `entry` merged into `ledger`
    /// (`Ledger::rewrite_json`); `entry` is `(file, header_type, old, new)`
    /// or None.
    #[pyo3(signature = (ledger, entry, source))]
    fn ledger_merge(
        &self,
        py: Python<'_>,
        ledger: &[u8],
        entry: Option<(Option<String>, String, String, String)>,
        source: &str,
    ) -> PyResult<String> {
        let entry = entry.map(|(file, header_type, old, new)| {
            fair_bioheaders_tools::migrate::LedgerEntry::new(file, header_type, old, new)
        });
        py.detach(|| migrate::ledger_merge(&self.engine, ledger, entry, source))
            .map_err(|e| migrate::migrate_err(py, &self.engine, &e, self.exact_decimals))
    }

    /// `check_paths` (M13.1); the engine gives the error document its
    /// provenance.
    #[pyo3(signature = (input, output, report, ledgers, patch))]
    fn migrate_check_paths(
        &self,
        py: Python<'_>,
        input: std::path::PathBuf,
        output: Option<std::path::PathBuf>,
        report: Option<std::path::PathBuf>,
        ledgers: Vec<std::path::PathBuf>,
        patch: Option<std::path::PathBuf>,
    ) -> PyResult<()> {
        let fail = |e: fair_bioheaders_tools::migrate::MigrateError| {
            migrate::migrate_err(py, &self.engine, &e, self.exact_decimals)
        };
        let paths = migrate::paths(input, output, report, ledgers, patch).map_err(fail)?;
        py.detach(|| fair_bioheaders_tools::migrate::check_paths(&paths))
            .map_err(fail)
    }

    /// The `bad-options` usage error (`MigrateUsageError`, with its M9.2
    /// document and a null pointer) for an argument the binding cannot hand
    /// the engine as a value: a string with a lone surrogate, a non-finite
    /// number. Returned, not raised: the caller raises it.
    fn migrate_bad_options(&self, py: Python<'_>, message: &str) -> Py<PyAny> {
        let e = fair_bioheaders_tools::migrate::MigrateError::bad_options(message.to_owned());
        migrate::migrate_err(py, &self.engine, &e, self.exact_decimals)
            .into_value(py)
            .into_any()
    }

    /// An `AtomicOutput` for `target` (M13.1).
    fn atomic_output(
        &self,
        py: Python<'_>,
        target: std::path::PathBuf,
    ) -> PyResult<migrate::NativeAtomicOutput> {
        migrate::NativeAtomicOutput::create(py, &self.engine, target)
    }

    /// Engine identity and configuration.
    #[getter]
    fn provenance<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        provenance_to_py(py, self.engine.provenance())
    }

    /// Test-only panic inside the engine (fault-injection builds only).
    #[cfg(feature = "fault-injection")]
    fn _test_panic(&self, py: Python<'_>) -> PyResult<()> {
        py.detach(|| self.engine.test_panic()).map_err(to_py_err)
    }
}

/// A push stream; feed from one thread at a time, cancel from any thread.
#[pyclass(
    frozen,
    module = "fair_bioheaders_tools._native",
    name = "NativeStream"
)]
struct NativeStream {
    verifier: Mutex<Option<Verifier>>,
    cancel: fair_bioheaders_tools::CancelHandle,
    exact_decimals: bool,
}

#[pymethods]
impl NativeStream {
    /// Feed bytes; returns True once later bytes cannot change the report:
    /// for validate, once the header block has ended (or failed); for
    /// validate-whole and verify, only after a failure.
    fn feed(&self, py: Python<'_>, data: &Bound<'_, PyAny>) -> PyResult<bool> {
        let run = |chunk: &[u8]| {
            let mut guard = self.verifier.try_lock().map_err(|_| EngineError::State {
                message: "the stream is in use by another thread".into(),
            })?;
            let verifier = guard.as_mut().ok_or_else(|| EngineError::State {
                message: "the stream is finished".into(),
            })?;
            verifier.feed(chunk)
        };
        let progress = if let Ok(bytes) = data.cast::<PyBytes>() {
            // `bytes` are immutable: borrow them while detached, no copy.
            let slice: &[u8] = bytes.as_bytes();
            py.detach(|| run(slice))
        } else {
            let owned: Vec<u8> = data.extract()?;
            py.detach(|| run(&owned))
        };
        progress
            .map(|p| p == fair_bioheaders_tools::Progress::Complete)
            .map_err(to_py_err)
    }

    /// Finish and return the report.
    fn finish<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let verifier = self
            .verifier
            .try_lock()
            .map_err(|_| StateError::new_err("the stream is in use by another thread"))?
            .take()
            .ok_or_else(|| StateError::new_err("the stream is finished"))?;
        let report = py.detach(|| verifier.finish()).map_err(to_py_err)?;
        report_to_py(py, &report, self.exact_decimals)
    }

    /// Cancel (thread-safe).
    fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Release the stream's engine state now (idempotent).
    fn close(&self) {
        if let Ok(mut guard) = self.verifier.try_lock() {
            guard.take();
        }
    }
}

/// The container the reference reads a genome path as ('fasta', 'gfa',
/// 'gff3'), or None ("unsupported file type").
#[pyfunction]
fn container_for_name(name: &str) -> Option<&'static str> {
    match fair_bioheaders_tools::header_report::container_for_name(name)? {
        Container::Fasta => Some("fasta"),
        Container::Gfa => Some("gfa"),
        Container::Gff3 => Some("gff3"),
        _ => None,
    }
}

/// This engine's copy of an FHGM lane as JSON text (`contract` `native` or
/// `draft`): the bundled registry entry and the SHA-256 of every file it
/// names, as this build carries them.
#[pyfunction]
fn fhgm_bundle(contract: &str) -> PyResult<&'static str> {
    let contract = match contract {
        "native" => FhgmContract::Native,
        "draft" => FhgmContract::Draft,
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown FHGM contract {other:?} (use 'native' or 'draft')"
            )));
        }
    };
    Ok(fair_bioheaders_tools::fhgm_bundle_json(contract))
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("ENGINE_VERSION", Engine::version())?;
    let (major, minor) = fair_bioheaders_tools::ABI_VERSION;
    m.add("ABI_VERSION", format!("{major}.{minor}"))?;
    m.add("OPERATIONS", pyo3::types::PyTuple::new(m.py(), OPERATIONS)?)?;
    m.add(
        "PY_UNICODE_VERSION",
        fair_bioheaders_tools::yaml::PY_UNICODE_VERSION,
    )?;
    m.add("FAULT_INJECTION", cfg!(feature = "fault-injection"))?;
    // Intern the SeqCol result's keys and statuses now (every status's
    // path), so converting a collection creates none when memory may be
    // short.
    seqcol_to_py(m.py(), Ok(SeqCol::default()))?;
    seqcol_to_py(m.py(), Err(SeqColError::Data(String::new())))?;
    seqcol_to_py(
        m.py(),
        Err(SeqColError::Limit(Box::new(Diagnostic::new(
            fair_bioheaders_tools::diagnostics::Code::LimitSeqColMemoryBytes,
            "",
        )))),
    )?;
    m.add_class::<NativeEngine>()?;
    m.add_function(wrap_pyfunction!(container_for_name, m)?)?;
    m.add_function(wrap_pyfunction!(fhgm_bundle, m)?)?;
    m.add_class::<NativeStream>()?;
    m.add_class::<migrate::NativePathMigration>()?;
    m.add_class::<migrate::NativeAtomicOutput>()?;
    let py = m.py();
    m.add("EngineError", py.get_type::<EngineErrorBase>())?;
    m.add("InternalError", py.get_type::<InternalError>())?;
    m.add("CancelledError", py.get_type::<CancelledError>())?;
    m.add("StateError", py.get_type::<StateError>())?;
    m.add("ProfileError", py.get_type::<ProfileError>())?;
    m.add("MigrateUsageError", py.get_type::<MigrateUsageError>())?;
    Ok(())
}
