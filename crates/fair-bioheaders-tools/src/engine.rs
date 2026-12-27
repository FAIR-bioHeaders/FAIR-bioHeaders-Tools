// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine: builder, one-shot reads and the push stream (Tools#207 §2).

use crate::checksum::{self, Scan};
use crate::diagnostics::Code;
use crate::family;
use crate::framing::{Framer, FramingError, Kind, Part};
use crate::gzip::{self, PushError};
use crate::report::{
    ChecksumResult, Diagnostic, Layer, LayerResult, LayerStatus, NotRunReason, Outcome, Provenance,
    Report, Selection, Severity,
};
use crate::room_mark::TryGrow;
use crate::schema::{self, Schemas};
use crate::selection::{Bundle, Choice, Profile, Selector};
use crate::value::Value;
use crate::yaml::{self, YamlLimits};
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The piece size in-memory inputs are fed in: framing then never holds a
/// whole multi-gigabyte input as one line buffer.
pub(crate) const FEED_CHUNK: usize = 64 << 10;

/// The read size for an input given by path ([`InputSource::Path`]): the
/// file is never held whole, only this much of it at a time.
const READ_CHUNK: usize = 1 << 20;

/// The C ABI version this engine implements.
pub const ABI_VERSION: (u32, u32) = (0, 8);

/// Where an input's bytes come from: a caller's buffer, or a file the engine
/// opens and reads to its end in chunks, never holding it whole (ABI 0.6).
/// Either way the bytes go through the same push stream, so a result read
/// from a path is the result of the same bytes as a buffer.
#[derive(Clone, Copy, Debug)]
pub enum InputSource<'a> {
    /// In-memory bytes, possibly gzip/BGZF compressed.
    Bytes(&'a [u8]),
    /// A regular file, opened once per call and read to its end. Opening or
    /// reading it fails the call with [`EngineError::Io`] naming the path.
    /// Anything else (a directory, a FIFO, a device, a socket) is
    /// [`EngineError::InvalidArgument`] and is never opened, so a call never
    /// blocks on a pipe with no writer or reads a device forever; a caller
    /// with such an input reads it itself and passes the bytes.
    Path(&'a Path),
}

impl<'a> From<&'a [u8]> for InputSource<'a> {
    fn from(bytes: &'a [u8]) -> InputSource<'a> {
        InputSource::Bytes(bytes)
    }
}

impl<'a> From<&'a Path> for InputSource<'a> {
    fn from(path: &'a Path) -> InputSource<'a> {
        InputSource::Path(path)
    }
}

/// An [`InputSource`] ready to read: a buffer, or a regular file opened.
pub(crate) enum OpenSource<'a> {
    Bytes(&'a [u8]),
    File(std::fs::File, &'a Path),
}

/// A file's identity (device and inode on Unix), so a file opened again
/// later in a call can be checked to be the one first opened.
pub(crate) type FileId = Option<(u64, u64)>;

/// Open `source`: a path must name a regular file. It is checked before it
/// is opened (a FIFO or device is never opened, so `open` cannot block on
/// one) and again on the opened file.
pub(crate) fn open_source(
    source: InputSource<'_>,
) -> Result<(OpenSource<'_>, FileId), EngineError> {
    let path = match source {
        InputSource::Bytes(bytes) => return Ok((OpenSource::Bytes(bytes), None)),
        InputSource::Path(path) => path,
    };
    let not_regular = || EngineError::InvalidArgument {
        message: format!("{}: not a regular file", path.display()),
    };
    let before = std::fs::metadata(path).map_err(|e| EngineError::io_at(path, &e))?;
    if !before.is_file() {
        return Err(not_regular());
    }
    let file = std::fs::File::open(path).map_err(|e| EngineError::io_at(path, &e))?;
    let after = file.metadata().map_err(|e| EngineError::io_at(path, &e))?;
    if !after.is_file() || file_id(&before) != file_id(&after) {
        return Err(not_regular());
    }
    Ok((OpenSource::File(file, path), file_id(&after)))
}

#[cfg(unix)]
fn file_id(metadata: &std::fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt;
    Some((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn file_id(_: &std::fs::Metadata) -> FileId {
    None
}

/// Open and close every path of a call before any is read, so a missing,
/// unreadable or non-regular file fails the call at once, not after the
/// sources before it have been read. Returns each source's identity for
/// [`reopen_source`]. Files are not held open meanwhile: a call may name
/// thousands.
pub(crate) fn check_sources<'a>(
    sources: impl IntoIterator<Item = InputSource<'a>>,
) -> Result<Vec<FileId>, EngineError> {
    sources
        .into_iter()
        .map(|source| open_source(source).map(|(_, id)| id))
        .collect()
}

/// Open `source` again for reading; a path must still name the file
/// [`check_sources`] opened.
pub(crate) fn reopen_source(
    source: InputSource<'_>,
    id: FileId,
) -> Result<OpenSource<'_>, EngineError> {
    let (open, now) = open_source(source)?;
    if now != id {
        if let InputSource::Path(path) = source {
            return Err(EngineError::InvalidArgument {
                message: format!("{}: replaced during the call", path.display()),
            });
        }
    }
    Ok(open)
}

/// Feed `reader` to `stream` 1 MiB at a time, to its end, or, with
/// `stop_at_complete`, until the stream is [`Progress::Complete`]; then
/// finish it.
fn read_into<R: Read>(
    mut stream: Verifier,
    mut reader: R,
    stop_at_complete: bool,
) -> Result<Report, EngineError> {
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(EngineError::io(&e)),
        };
        if stream.feed(&buffer[..n])? == Progress::Complete && stop_at_complete {
            break;
        }
    }
    stream.finish()
}

/// Call `each` with `source`'s bytes in pieces of at most [`FEED_CHUNK`],
/// in order: a buffer's slices, or the file read [`READ_CHUNK`] at a time.
/// `each` returns whether it wants more; reading stops when it does not (a
/// stream that has failed ignores later bytes, so they are not read).
pub(crate) fn for_each_chunk(
    source: OpenSource<'_>,
    mut each: impl FnMut(&[u8]) -> Result<bool, EngineError>,
) -> Result<(), EngineError> {
    match source {
        OpenSource::Bytes(bytes) => {
            for chunk in bytes.chunks(FEED_CHUNK) {
                if !each(chunk)? {
                    break;
                }
            }
        }
        OpenSource::File(mut file, path) => {
            let mut buffer = vec![0u8; READ_CHUNK];
            loop {
                let n = match file.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(EngineError::io_at(path, &e)),
                };
                for chunk in buffer[..n].chunks(FEED_CHUNK) {
                    if !each(chunk)? {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}

/// Which checks to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Everything except the checksum layer (the Python `validate` command).
    Validate,
    /// Every layer including the covered-bytes checksum.
    Verify,
}

/// The input container.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Container {
    /// Sniff from content (never from a file name).
    Auto,
    /// FASTA (FHR, FHP and, where available, FHT headers).
    Fasta,
    /// FASTA expected to carry an FHP header (R17 still decides).
    FhpFasta,
    /// GFA.
    Gfa,
    /// GFF3 with an FHGFF3 header.
    Gff3,
    /// A YAML metadata file.
    MetadataYaml,
    /// A JSON metadata file.
    MetadataJson,
}

impl Container {
    pub(crate) fn kind(self) -> Option<Kind> {
        match self {
            Container::Fasta | Container::FhpFasta => Some(Kind::Fasta),
            Container::Gfa => Some(Kind::Gfa),
            Container::Gff3 => Some(Kind::Gff3),
            _ => None,
        }
    }

    /// The lower-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Container::Auto => "auto",
            Container::Fasta => "fasta",
            Container::FhpFasta => "fhp-fasta",
            Container::Gfa => "gfa",
            Container::Gff3 => "gff3",
            Container::MetadataYaml => "metadata-yaml",
            Container::MetadataJson => "metadata-json",
        }
    }
}

/// A resource bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitKind {
    /// Bytes of header lines.
    HeaderBytes,
    /// Number of header lines.
    HeaderLines,
    /// YAML/JSON nodes.
    YamlNodes,
    /// YAML/JSON nesting depth.
    YamlDepth,
    /// Metadata file bytes after decompression.
    MetadataBytes,
    /// Decompressed bytes an operation may buffer.
    InMemoryDecompressedBytes,
    /// Bytes of one scalar.
    ScalarBytes,
    /// Consumer exact-integer bits (unset = exact).
    ConsumerExactIntegerBits,
    /// Parents one parent-link call accepts.
    ParentLinkParents,
    /// Bytes of one parent label in a parent-link call.
    ParentLinkLabelBytes,
    /// Bytes a SeqCol collection may hold, as [`crate::seqcol::RECORD_BYTES`]
    /// counts them (its names, sequence identifiers and lengths, and its
    /// share of a result document). Separate from
    /// [`LimitKind::InMemoryDecompressedBytes`], which does not bound a
    /// collection.
    SeqColMemoryBytes,
}

impl LimitKind {
    /// All kinds.
    /// New kinds are appended, so the C ABI's integer kinds stay stable.
    pub const ALL: [LimitKind; 11] = [
        LimitKind::HeaderBytes,
        LimitKind::HeaderLines,
        LimitKind::YamlNodes,
        LimitKind::YamlDepth,
        LimitKind::MetadataBytes,
        LimitKind::InMemoryDecompressedBytes,
        LimitKind::ScalarBytes,
        LimitKind::ConsumerExactIntegerBits,
        LimitKind::ParentLinkParents,
        LimitKind::ParentLinkLabelBytes,
        LimitKind::SeqColMemoryBytes,
    ];

    /// The snake-case name.
    pub fn as_str(self) -> &'static str {
        match self {
            LimitKind::HeaderBytes => "header_bytes",
            LimitKind::HeaderLines => "header_lines",
            LimitKind::YamlNodes => "yaml_nodes",
            LimitKind::YamlDepth => "yaml_depth",
            LimitKind::MetadataBytes => "metadata_bytes",
            LimitKind::InMemoryDecompressedBytes => "in_memory_decompressed_bytes",
            LimitKind::ScalarBytes => "scalar_bytes",
            LimitKind::ConsumerExactIntegerBits => "consumer_exact_integer_bits",
            LimitKind::ParentLinkParents => "parent_link_parents",
            LimitKind::ParentLinkLabelBytes => "parent_link_label_bytes",
            LimitKind::SeqColMemoryBytes => "seqcol_memory_bytes",
        }
    }

    pub(crate) fn default_value(self) -> Option<u64> {
        Some(match self {
            LimitKind::HeaderBytes => 1 << 20,
            LimitKind::HeaderLines => 10_000,
            LimitKind::YamlNodes => 20_000,
            LimitKind::YamlDepth => 64,
            LimitKind::MetadataBytes => 64 << 20,
            LimitKind::InMemoryDecompressedBytes => 1 << 30,
            LimitKind::ScalarBytes => 1 << 20,
            LimitKind::ParentLinkParents => 4096,
            LimitKind::ParentLinkLabelBytes => 4096,
            LimitKind::SeqColMemoryBytes => 1 << 31,
            LimitKind::ConsumerExactIntegerBits => return None,
        })
    }
}

/// A call failure (never a verdict).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    /// Reading the input failed.
    Io {
        /// Description (naming the path, when there is one).
        message: String,
        /// The OS error number, when the OS reported one.
        os_error: Option<i32>,
        /// The file concerned, when there is one.
        path: Option<std::path::PathBuf>,
    },
    /// The stream was cancelled.
    Cancelled,
    /// An argument was invalid.
    InvalidArgument {
        /// Description.
        message: String,
    },
    /// The requested profile or lane is not available.
    IncompatibleProfile {
        /// Description.
        message: String,
    },
    /// The stream is finished, cancelled or poisoned.
    State {
        /// Description.
        message: String,
    },
    /// A contained internal failure (panic).
    Internal {
        /// Description.
        message: String,
    },
    /// The gzip decoder's memory could not be had (Tools#310): the host's
    /// condition, never a verdict. Every caller with an out-of-memory error
    /// reports it as that error ([`crate::gzip::decoder_memory`]); the C
    /// ABI and the Wasm module as `FH_E_RANGE`, Python as `MemoryError`.
    /// Displayed as the internal error it was carried as before this
    /// variant, so every message is unchanged.
    DecoderMemory(crate::gzip::DecoderMemory),
}

impl EngineError {
    /// An I/O failure with no path.
    pub fn io(error: &std::io::Error) -> EngineError {
        EngineError::Io {
            message: error.to_string(),
            os_error: error.raw_os_error(),
            path: None,
        }
    }

    /// An I/O failure on `path`, named in the message.
    pub fn io_at(path: &Path, error: &std::io::Error) -> EngineError {
        EngineError::Io {
            message: format!("{}: {error}", path.display()),
            os_error: error.raw_os_error(),
            path: Some(path.to_owned()),
        }
    }
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EngineError::Io { message, .. } => write!(f, "I/O error: {message}"),
            EngineError::Cancelled => f.write_str("cancelled"),
            EngineError::InvalidArgument { message } => write!(f, "invalid argument: {message}"),
            EngineError::IncompatibleProfile { message } => {
                write!(f, "incompatible profile: {message}")
            }
            EngineError::State { message } => write!(f, "invalid state: {message}"),
            EngineError::Internal { message } => write!(f, "internal error: {message}"),
            EngineError::DecoderMemory(m) => write!(f, "internal error: {m}"),
        }
    }
}

impl std::error::Error for EngineError {}

/// The profile an engine uses unless one is chosen (specs/020: `family-1`,
/// whose raw-main reads as Specification v1.0.0).
pub const DEFAULT_PROFILE: &str = "family-1";

/// Builds an [`Engine`].
#[derive(Clone, Debug)]
pub struct EngineBuilder {
    profile: String,
    limits: Vec<(LimitKind, u64, bool)>,
    lanes: Vec<String>,
}

impl Default for EngineBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineBuilder {
    /// The default `family-1` profile (specs/020) with specification
    /// limits. Pass `profile("python")` for the toolkit 0.13 baseline
    /// (raw-main reads as v0.8.0).
    pub fn new() -> EngineBuilder {
        EngineBuilder {
            profile: DEFAULT_PROFILE.into(),
            limits: Vec::new(),
            lanes: Vec::new(),
        }
    }

    /// Select a consumer support profile.
    pub fn profile(mut self, id: &str) -> Self {
        self.profile = id.to_owned();
        self
    }

    /// Lower (or keep) a limit.
    pub fn limit(mut self, kind: LimitKind, value: u64) -> Self {
        self.limits.push((kind, value, false));
        self
    }

    /// Raise a limit above the specification value (recorded in provenance).
    pub fn raise_limit(mut self, kind: LimitKind, value: u64) -> Self {
        self.limits.push((kind, value, true));
        self
    }

    /// Open an opt-in draft lane (`fht`).
    pub fn draft_lane(mut self, lane: &str) -> Self {
        self.lanes.push(lane.to_owned());
        self
    }

    /// Build the engine.
    pub fn build(self) -> Result<Engine, EngineError> {
        guard(|| self.build_inner())
    }

    fn build_inner(self) -> Result<Engine, EngineError> {
        let profile =
            Profile::load(&self.profile).ok_or_else(|| EngineError::IncompatibleProfile {
                message: format!("unknown profile {:?}", self.profile),
            })?;
        for lane in &self.lanes {
            if !profile.draft_lanes.contains(lane) {
                return Err(EngineError::IncompatibleProfile {
                    message: format!(
                        "draft lane {lane:?} is not available in profile {:?}",
                        profile.id
                    ),
                });
            }
        }
        let mut limits = Limits::defaults(profile.consumer_exact_integer_bits.map(u64::from));
        for (kind, value, raise) in self.limits {
            if value == 0 {
                return Err(EngineError::InvalidArgument {
                    message: format!("limit {} must be positive", kind.as_str()),
                });
            }
            let current = limits.get(kind);
            let spec = kind.default_value().or(current);
            match spec {
                Some(spec) if value > spec && !raise => {
                    return Err(EngineError::InvalidArgument {
                        message: format!(
                            "limit {} = {value} is above the specification value {spec}; use raise_limit",
                            kind.as_str()
                        ),
                    });
                }
                _ => {}
            }
            limits.set(kind, value, raise && spec.is_some_and(|s| value > s));
        }
        let fht_lane = self.lanes.iter().any(|l| l == "fht");
        let bundle = Bundle::load();
        let files = crate::selection::profile_files(&bundle, &profile);
        let schemas =
            Schemas::compile_files(&files).map_err(|message| EngineError::Internal { message })?;
        let provenance = Provenance {
            engine_version: env!("CARGO_PKG_VERSION").to_owned(),
            abi_version: format!("{}.{}", ABI_VERSION.0, ABI_VERSION.1),
            bundle_id: bundle.bundle_id.clone(),
            bundle_manifest_sha256: bundle.manifest_sha256.clone(),
            spec_commit: bundle.spec_commit.clone(),
            profile_id: profile.id.clone(),
            profile_sha256: profile.sha256.clone(),
            limits_applied: limits.applied(),
        };
        let selector = Selector::new(bundle, profile, fht_lane);
        Ok(Engine {
            inner: Arc::new(Inner {
                selector,
                schemas,
                limits,
                provenance,
            }),
        })
    }
}

#[derive(Clone, Debug)]
struct Limits {
    values: Vec<(LimitKind, Option<u64>, bool)>,
}

impl Limits {
    fn defaults(consumer_bits: Option<u64>) -> Limits {
        Limits {
            values: LimitKind::ALL
                .iter()
                .map(|k| {
                    let value = if *k == LimitKind::ConsumerExactIntegerBits {
                        consumer_bits
                    } else {
                        k.default_value()
                    };
                    (*k, value, false)
                })
                .collect(),
        }
    }

    fn get(&self, kind: LimitKind) -> Option<u64> {
        self.values
            .iter()
            .find(|(k, _, _)| *k == kind)
            .and_then(|(_, v, _)| *v)
    }

    fn set(&mut self, kind: LimitKind, value: u64, raised: bool) {
        for entry in &mut self.values {
            if entry.0 == kind {
                entry.1 = Some(value);
                entry.2 = raised;
            }
        }
    }

    fn applied(&self) -> Vec<(String, u64, bool)> {
        self.values
            .iter()
            .filter_map(|(k, v, r)| v.map(|v| (k.as_str().to_owned(), v, *r)))
            .collect()
    }

    fn yaml(&self) -> YamlLimits {
        let header = self.get(LimitKind::HeaderBytes).unwrap_or(u64::MAX);
        YamlLimits {
            nodes: self.get(LimitKind::YamlNodes).unwrap_or(u64::MAX),
            depth: self.get(LimitKind::YamlDepth).unwrap_or(u64::MAX),
            scalar_bytes: self.get(LimitKind::ScalarBytes).unwrap_or(header),
        }
    }
}

#[derive(Debug)]
struct Inner {
    selector: Selector,
    schemas: Schemas,
    limits: Limits,
    provenance: Provenance,
}

/// What the engine can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Profiles compiled in.
    pub profiles: Vec<String>,
    /// Containers.
    pub containers: Vec<String>,
    /// Draft lanes of this engine's profile.
    pub draft_lanes: Vec<String>,
    /// Rule ids the diagnostics registry maps to.
    pub rules: Vec<String>,
}

/// An immutable, thread-shareable engine.
#[derive(Clone, Debug)]
pub struct Engine {
    inner: Arc<Inner>,
}

pub(crate) fn guard<T, E: From<EngineError>>(f: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(payload) => Err(E::from(EngineError::Internal {
            message: panic_message(&payload),
        })),
    }
}

fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_owned()
    }
}

impl Engine {
    /// Validate a metadata-only document against the exact selected bundled
    /// root. Only an absent root checksum is permitted; supplied checksums and
    /// all other constraints remain checked. No checksum value is invented.
    /// Unlike reference conversion, schema evaluation uses the exact original
    /// values rather than values rounded through a YAML serialization.
    pub fn validate_metadata_document(
        &self,
        record: &Value,
        selected_schema: &serde_json::Value,
    ) -> Result<Vec<Diagnostic>, crate::combine::CombineError> {
        guard(|| {
            // Reuse emitter depth/finiteness bounds before recursive schema
            // evaluation, but do not reparse or substitute the emitted values.
            let text = crate::serialize::yaml(record)
                .map_err(|e| crate::combine::serialize_error(self, record, e))?;
            // Preserve configured metadata-size, depth, node and scalar
            // limits through the shared reader. Discard its parsed values:
            // schema evaluation below must use the exact original record.
            self.read_metadata(Container::MetadataYaml, text.as_bytes())?;
            if !matches!(record, Value::Object(_)) {
                return Err(crate::combine::CombineError::Rejected(Box::new(
                    Diagnostic::new(
                        Code::InputNotObject,
                        "FHR metadata must be an object with string keys",
                    ),
                )));
            }
            let mut ev = Evaluation::new(Operation::Validate, self.provenance().clone());
            ev.container = Container::MetadataYaml;
            ev.ran(Layer::Yaml);
            evaluate_record_mode(&self.inner, &mut ev, record, None, Some(selected_schema));
            let report = ev.finish();
            if let Some(d) = report
                .diagnostics
                .iter()
                .find(|d| d.severity == Severity::Error)
            {
                return Err(crate::combine::CombineError::Rejected(Box::new(d.clone())));
            }
            Ok(report
                .diagnostics
                .into_iter()
                .filter(|d| d.severity == Severity::Warning)
                .collect())
        })
    }

    /// Read one JSON (`Container::MetadataJson`) or YAML
    /// (`Container::MetadataYaml`) document as a [`Value`] of any type, with
    /// this engine's reader and YAML limits, as the parity tests read a
    /// value they hand to [`Engine::genome_reference_result`] (the C ABI and
    /// the Python binding pass a `genomeReference` this way). The bytes must
    /// be UTF-8 with no byte order mark. An empty YAML stream is
    /// [`Value::Null`] (PyYAML's `None`).
    ///
    /// A reader limit reached is [`HeaderReportError::Limit`](crate::HeaderReportError::Limit), so a caller
    /// reports it as the comparison's own `limit` status, like a genome's.
    /// Anything unreadable, or another container, is
    /// [`HeaderReportError::Engine`](crate::HeaderReportError::Engine) with [`EngineError::InvalidArgument`]
    /// and the reader's message.
    pub fn read_document_value(
        &self,
        container: Container,
        document: &[u8],
    ) -> Result<Value, crate::header_report::HeaderReportError> {
        use crate::header_report::HeaderReportError;
        let invalid =
            |message: String| HeaderReportError::Engine(EngineError::InvalidArgument { message });
        guard(|| {
            let text = std::str::from_utf8(document)
                .map_err(|_| invalid("the document is not UTF-8".into()))?;
            if text.starts_with('\u{feff}') {
                return Err(invalid("the document starts with a byte order mark".into()));
            }
            let loaded = match container {
                Container::MetadataJson => crate::json::load(text, self.yaml_limits()),
                Container::MetadataYaml => crate::yaml::load(text, self.yaml_limits()),
                _ => {
                    return Err(invalid(
                        "a document value is read as metadata-json or metadata-yaml".into(),
                    ));
                }
            }
            .map_err(|e| {
                if crate::diagnostics::entry(e.code).code.starts_with("LIMIT.") {
                    HeaderReportError::Limit(Box::new(Diagnostic::new(e.code, e.message)))
                } else {
                    invalid(e.message)
                }
            })?;
            Ok(loaded.value.unwrap_or(Value::Null))
        })
    }

    /// A default engine (the `family-1` profile, [`DEFAULT_PROFILE`]).
    pub fn new() -> Result<Engine, EngineError> {
        EngineBuilder::new().build()
    }

    /// The engine (crate) version.
    pub(crate) fn limit(&self, kind: LimitKind) -> Option<u64> {
        self.inner.limits.get(kind)
    }

    /// The header type a record's `schema` names when it parses as a
    /// FAIR-bioHeaders schema URL, bundled or not (`None` for an absent or
    /// foreign value, which rule V5 would read as FHR). Used by the C3
    /// parent classification, which types parents as the reference does.
    pub(crate) fn schema_header_type(&self, metadata: Option<&Value>) -> Option<String> {
        let schema = metadata?.get("schema")?.as_str()?;
        self.inner.selector.parse(schema).map(|(kind, _, _)| kind)
    }

    /// The record's header type as the reference's `header_type` reads it
    /// (`FHR` for an absent or foreign `schema`).
    pub(crate) fn record_header_type(&self, record: &Value) -> String {
        self.inner.selector.record_header_type(record)
    }

    /// The selector (bundle, profile and lanes) this engine reads with.
    pub(crate) fn selector(&self) -> &Selector {
        &self.inner.selector
    }

    /// The compiled bundled schemas.
    pub(crate) fn schemas(&self) -> &Schemas {
        &self.inner.schemas
    }

    /// The YAML limits this engine loads headers with.
    pub(crate) fn yaml_limits(&self) -> YamlLimits {
        self.inner.limits.yaml()
    }

    /// Decode (gzip/BGZF by magic) and frame `input` as the sequence
    /// `container`, to its end: the scan (header lines, directives and
    /// checksum state), or the first decoding, framing or limit failure.
    pub(crate) fn scan_sequence(
        &self,
        container: Container,
        input: &[u8],
    ) -> Result<Result<Box<Scan>, Diagnostic>, EngineError> {
        self.scan_sequence_source(container, OpenSource::Bytes(input))
    }

    /// [`Engine::scan_sequence`] of a buffer or an opened file.
    pub(crate) fn scan_sequence_source(
        &self,
        container: Container,
        input: OpenSource<'_>,
    ) -> Result<Result<Box<Scan>, Diagnostic>, EngineError> {
        if container.kind().is_none() {
            return Err(EngineError::InvalidArgument {
                message: format!("{} is not a sequence container", container.as_str()),
            });
        }
        let mut stream = self.stream(Operation::Verify, container);
        for_each_chunk(input, |chunk| Ok(stream.feed(chunk)? == Progress::NeedMore))?;
        stream.finish_scan()
    }

    /// [`Engine::scan_sequence`] in bounded memory ([`Verifier::bounded`]).
    pub(crate) fn try_scan_sequence(
        &self,
        container: Container,
        input: &[u8],
    ) -> Result<Result<Box<Scan>, Diagnostic>, VerifyError> {
        let mut stream = self.stream(Operation::Verify, container).bounded();
        for chunk in input.chunks(FEED_CHUNK) {
            if stream.try_feed(chunk)? == Progress::Complete {
                break;
            }
        }
        if stream.out_of_memory || !stream.room(VERIFY_ROOM) {
            return Err(verify_out_of_memory());
        }
        stream.finish_scan_checked()
    }

    /// Whether this engine's profile carries FHT in FASTA (R17).
    pub(crate) fn fht_available(&self) -> bool {
        self.inner.selector.shared_fht_available()
    }

    /// Container sniffing shared with [`crate::strip`] (content only, never
    /// a file name).
    pub(crate) fn sniff_container(start: &[u8]) -> Container {
        sniff(start)
    }

    pub fn version() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    /// Engine identity and configuration.
    pub fn provenance(&self) -> &Provenance {
        &self.inner.provenance
    }

    /// Capabilities.
    pub fn capabilities(&self) -> Capabilities {
        let mut rules: Vec<String> = crate::diagnostics::REGISTRY
            .iter()
            .filter_map(|e| e.rule.map(str::to_owned))
            .collect();
        rules.sort();
        rules.dedup();
        Capabilities {
            profiles: fair_bioheaders_tools_bundles::PROFILES
                .iter()
                .map(|(id, _)| (*id).to_owned())
                .collect(),
            containers: [
                "fasta",
                "fhp-fasta",
                "gfa",
                "gff3",
                "metadata-yaml",
                "metadata-json",
            ]
            .map(str::to_owned)
            .to_vec(),
            draft_lanes: self.inner.selector.profile().draft_lanes.clone(),
            rules,
        }
    }

    /// [`Engine::verify_bytes`] in bounded memory: a bounded stream
    /// ([`Verifier::bounded`]) fed the input in the same pieces, so the
    /// report is [`Engine::verify_bytes`]'s whenever memory suffices, and
    /// memory that runs out is [`VerifyError::OutOfMemory`].
    pub fn try_verify_bytes(
        &self,
        op: Operation,
        container: Container,
        input: &[u8],
    ) -> Result<Report, VerifyError> {
        let mut stream = self.stream(op, container).bounded();
        for chunk in input.chunks(FEED_CHUNK) {
            if stream.try_feed(chunk)? == Progress::Complete && op == Operation::Validate {
                break;
            }
        }
        stream.try_finish()
    }

    /// Read an in-memory input.
    pub fn verify_bytes(
        &self,
        op: Operation,
        container: Container,
        input: &[u8],
    ) -> Result<Report, EngineError> {
        let mut stream = self.stream(op, container);
        for chunk in input.chunks(FEED_CHUNK) {
            if stream.feed(chunk)? == Progress::Complete && op == Operation::Validate {
                break;
            }
        }
        stream.finish()
    }

    /// [`Engine::verify_bytes`] for `Operation::Verify` of a buffer or a file,
    /// also returning the sequence scan the report was read from (one read
    /// serves both).
    pub(crate) fn verify_source_keeping_scan(
        &self,
        container: Container,
        input: OpenSource<'_>,
    ) -> Result<(Report, Option<KeptScan>), EngineError> {
        let mut stream = self.stream(Operation::Verify, container);
        // A Verify stream is Complete only once it has failed.
        for_each_chunk(input, |chunk| Ok(stream.feed(chunk)? == Progress::NeedMore))?;
        stream.finish_keeping_scan()
    }

    /// An `Operation::Verify` read of a buffer or a file, to its end.
    pub(crate) fn verify_source(
        &self,
        container: Container,
        input: OpenSource<'_>,
    ) -> Result<Report, EngineError> {
        let mut stream = self.stream(Operation::Verify, container);
        for_each_chunk(input, |chunk| Ok(stream.feed(chunk)? == Progress::NeedMore))?;
        stream.finish()
    }

    /// Read from a reader: to its end for Verify; for Validate, only until the
    /// header block has ended ([`Progress::Complete`]), so no body bytes are
    /// read after the header (a live pipe is not waited on).
    pub fn verify_reader<R: Read>(
        &self,
        op: Operation,
        container: Container,
        reader: R,
    ) -> Result<Report, EngineError> {
        read_into(
            self.stream(op, container),
            reader,
            op == Operation::Validate,
        )
    }

    /// Read a file.
    pub fn verify_path(
        &self,
        op: Operation,
        container: Container,
        path: &Path,
    ) -> Result<Report, EngineError> {
        let file = std::fs::File::open(path).map_err(|e| EngineError::io_at(path, &e))?;
        self.verify_reader(op, container, file)
    }

    /// A push stream.
    pub fn stream(&self, op: Operation, container: Container) -> Verifier {
        Verifier::new(self.clone(), op, container)
    }

    /// A push stream for a Validate that frames and decodes the whole input,
    /// as Verify does, instead of stopping at the end of the header block.
    /// The report is Validate's (every layer except the checksum, which is
    /// `not_run(not-requested)`; no digest is computed), so it has the shape
    /// of a header-only Validate's report and does not record which of the
    /// two produced it: the caller knows the operation it ran. Body findings are
    /// included: a late FHR line (R10) and the transport's failures,
    /// including gzip damage after the header block and its end-of-input
    /// checks. The framing- and YAML-layer outcome and the metadata are
    /// those of Verify on the same bytes, however they are split. This is
    /// the scope of a toolkit read hook that keeps the Python reader's
    /// behaviour (specs/006 clarification of 2026-11-28; specs/018).
    /// [`Verifier::feed`] returns [`Progress::Complete`] only after a
    /// failure, as for Verify.
    pub fn validate_whole_stream(&self, container: Container) -> Verifier {
        let mut stream = Verifier::new(self.clone(), Operation::Validate, container);
        stream.whole_input = true;
        stream
    }

    /// [`Engine::validate_whole_stream`] over a reader, read to its end, or
    /// to its first failure (later bytes cannot change the report), as
    /// [`Engine::verify_reader`] reads for Verify.
    pub fn validate_whole_reader<R: Read>(
        &self,
        container: Container,
        reader: R,
    ) -> Result<Report, EngineError> {
        read_into(self.validate_whole_stream(container), reader, true)
    }

    /// [`Engine::validate_whole_reader`] over a file opened as
    /// [`Engine::verify_path`] opens it: whatever it names is read (a FIFO
    /// or `/dev/stdin` to its end; a directory fails with the read's I/O
    /// error), so the three operations treat a path alike.
    pub fn validate_whole_path(
        &self,
        container: Container,
        path: &Path,
    ) -> Result<Report, EngineError> {
        let file = std::fs::File::open(path).map_err(|e| EngineError::io_at(path, &e))?;
        self.validate_whole_reader(container, file)
    }

    /// [`Engine::validate_whole_stream`] over a buffer or a regular file
    /// (an [`InputSource`] path must name a regular file, as in a batch),
    /// read to its end, or to its first failure (later bytes cannot change
    /// the report). For any path, as Verify reads it, use
    /// [`Engine::validate_whole_path`].
    pub fn validate_whole(
        &self,
        container: Container,
        input: InputSource<'_>,
    ) -> Result<Report, EngineError> {
        let (source, _) = open_source(input)?;
        let mut stream = self.validate_whole_stream(container);
        for_each_chunk(
            source,
            |chunk| Ok(stream.feed(chunk)? == Progress::NeedMore),
        )?;
        stream.finish()
    }

    #[cfg(feature = "fault-injection")]
    /// Test-only: panic inside a guarded engine call.
    pub fn test_panic(&self) -> Result<(), EngineError> {
        guard(|| panic!("fault-injection: deliberate engine panic"))
    }
}

/// Whether a stream needs more input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Feed more.
    NeedMore,
    /// For Validate: the header block has ended (or the read already failed);
    /// the host may stop reading and call [`Verifier::finish`]. Later bytes are
    /// then not read: they are not checked for late header lines, and the
    /// transport's end-of-input checks (gzip trailer, truncation) are not part
    /// of a Validate result. For Verify, and for a Validate of the whole input
    /// ([`Engine::validate_whole_stream`]), it is returned only after a
    /// failure.
    Complete,
}

/// A cancellation handle usable from any thread.
#[derive(Clone, Debug)]
pub struct CancelHandle(Arc<AtomicBool>);

impl CancelHandle {
    /// Request cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

enum Transport {
    Sniff(Vec<u8>),
    Plain,
    Gzip(Box<gzip::Decoder>),
}

enum Body {
    Undecided(Vec<u8>),
    Sequence {
        kind: Kind,
        framer: Box<Framer>,
        scan: Box<Scan>,
    },
    Metadata {
        json: bool,
        buffer: Vec<u8>,
    },
}

enum StreamState {
    Open,
    Poisoned,
}

/// A push-mode reader.
pub struct Verifier {
    engine: Engine,
    op: Operation,
    container: Container,
    transport: Transport,
    body: Body,
    failure: Option<Diagnostic>,
    cancelled: Arc<AtomicBool>,
    state: StreamState,
    since_check: u64,
    /// Bytes of the undecided buffer already found blank (sniffing).
    sniffed: usize,
    /// Whether `evaluate` keeps the sequence scan it read
    /// ([`Verifier::finish_keeping_scan`]), and the scan kept.
    keep_scan: bool,
    kept: Option<KeptScan>,
    /// A Validate stream that frames and decodes the whole input
    /// ([`Engine::validate_whole_stream`]), not the header block only.
    whole_input: bool,
    /// Whether the stream's memory is bounded ([`Verifier::bounded`]), and
    /// whether a fallible allocation of a bounded stream failed.
    bounded: bool,
    out_of_memory: bool,
    /// Whether a chunk was fed ([`Verifier::bounded`] must come before).
    fed: bool,
}

/// Why a bounded read ([`Verifier::bounded`]) gave no report.
#[derive(Clone, Debug)]
pub enum VerifyError {
    /// A call failure, as [`Verifier::feed`] and [`Verifier::finish`] give it.
    Engine(EngineError),
    /// Memory ran out: a condition of the host, not of the input (with more
    /// memory the same input gives its report). The bindings report it as a
    /// call failure (`FH_E_RANGE`) with this message.
    OutOfMemory(String),
}

impl From<EngineError> for VerifyError {
    fn from(error: EngineError) -> VerifyError {
        match crate::gzip::decoder_memory(&error) {
            Some(message) => VerifyError::OutOfMemory(message),
            None => VerifyError::Engine(error),
        }
    }
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VerifyError::Engine(e) => e.fmt(f),
            VerifyError::OutOfMemory(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for VerifyError {}

/// Working room a bounded read ([`Verifier::bounded`]) reserves and releases
/// before each feed and before the end of its input, in Wasm only (where
/// memory only grows; combine's `room::RESERVED`): for what those steps
/// allocate infallibly (the gzip decoder, about 110 KiB, made at the first
/// push of a gzip input, and its pieces; the framer's few bytes of state; a
/// diagnostic; the binding's result).
pub const VERIFY_ROOM: usize = 256 << 10;

/// Room a bounded read charges per byte of the GFF3 directives it keeps
/// (names and decoded values, up to 3 bytes a byte of a 64 KiB line),
/// beside the header block's: an FHGFF3 record's directive warnings quote
/// the values in messages that grow by doubling (review of #322). Measured
/// in Node: four 64 KiB directive lines of invalid UTF-8 quoted in warnings
/// trap without it and fit with 2 bytes a byte; 4 leaves a margin.
pub(crate) const PER_DIRECTIVE_BYTE: usize = 4;

/// [`EngineError::State`] for [`Verifier::feed`] or [`Verifier::finish`] of
/// a bounded stream.
fn bounded_misuse() -> EngineError {
    EngineError::State {
        message: "a bounded stream is read with try_feed and try_finish".into(),
    }
}

/// The message of [`VerifyError::OutOfMemory`] for the input's pieces.
fn verify_out_of_memory() -> VerifyError {
    VerifyError::OutOfMemory(
        "memory ran out reading the input (the header block, or the room to read a piece of \
         it); use a host with more memory"
            .to_owned(),
    )
}

/// A sequence scan an evaluation read, with the sequence kind it was read as,
/// or the decoding, framing or limit failure that stopped it (with the kind
/// when it was known).
pub(crate) type KeptScan = (Option<Kind>, Result<Box<Scan>, Diagnostic>);

impl Verifier {
    fn new(engine: Engine, op: Operation, container: Container) -> Verifier {
        Verifier {
            engine,
            op,
            container,
            transport: Transport::Sniff(Vec::new()),
            body: Body::Undecided(Vec::new()),
            failure: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            state: StreamState::Open,
            since_check: 0,
            sniffed: 0,
            keep_scan: false,
            kept: None,
            whole_input: false,
            bounded: false,
            out_of_memory: false,
            fed: false,
        }
    }

    /// Bound the stream's memory (spec 017 T013h): what it keeps grows
    /// fallibly (the sniffing and undecided buffers, a metadata input, the
    /// framer's header lines, the scan's copies), and a chunk is framed in
    /// place rather than copied. [`Verifier::try_feed`] and
    /// [`Verifier::try_finish`] then return [`VerifyError::OutOfMemory`]
    /// where memory runs out, rather than abort. In Wasm (combine's
    /// `room::RESERVED`) each feed and the end of input first reserve and
    /// release [`VERIFY_ROOM`], and the evaluation reserves room for the
    /// record read from the header block (by its size, nodes and numbers'
    /// exponents, as combine charges a metadata read) and arms the record
    /// checks' room (combine's `room::SchemaRoom`). The report is the
    /// unbounded stream's whenever memory suffices. Call it before the
    /// first feed (a debug build asserts it). A bounded stream is read only
    /// with [`Verifier::try_feed`] and [`Verifier::try_finish`]:
    /// [`Verifier::feed`] and [`Verifier::finish`] refuse it
    /// ([`EngineError::State`]), since they could not report memory that
    /// ran out, and their report would be read from an incomplete input.
    pub fn bounded(mut self) -> Verifier {
        debug_assert!(!self.fed, "Verifier::bounded after the first feed");
        self.bounded = true;
        self
    }

    /// Whether this stream reads only up to the end of the header block:
    /// a Validate stream, unless it was made by
    /// [`Engine::validate_whole_stream`].
    fn header_only(&self) -> bool {
        self.op == Operation::Validate && !self.whole_input
    }

    /// A handle that cancels this stream.
    pub fn cancel_handle(&self) -> CancelHandle {
        CancelHandle(self.cancelled.clone())
    }

    /// Feed one chunk. A bounded stream ([`Verifier::bounded`]) is fed with
    /// [`Verifier::try_feed`] instead: here it is [`EngineError::State`].
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Progress, EngineError> {
        if self.bounded {
            return Err(bounded_misuse());
        }
        self.feed_checked(chunk)
    }

    /// [`Verifier::feed`] of either kind of stream.
    fn feed_checked(&mut self, chunk: &[u8]) -> Result<Progress, EngineError> {
        self.fed = true;
        if matches!(self.state, StreamState::Poisoned) {
            return Err(EngineError::State {
                message: "the stream failed internally and cannot be used".into(),
            });
        }
        let result = catch_unwind(AssertUnwindSafe(|| self.feed_inner(chunk)));
        match result {
            Ok(r) => r,
            Err(payload) => {
                self.state = StreamState::Poisoned;
                Err(EngineError::Internal {
                    message: panic_message(&payload),
                })
            }
        }
    }

    /// [`Verifier::feed`] of a bounded stream ([`Verifier::bounded`]): memory
    /// that runs out is [`VerifyError::OutOfMemory`], and the stream must
    /// not be used after it.
    pub fn try_feed(&mut self, chunk: &[u8]) -> Result<Progress, VerifyError> {
        if !self.bounded {
            return Err(VerifyError::Engine(EngineError::State {
                message: "Verifier::try_feed on a stream that is not bounded".into(),
            }));
        }
        if self.out_of_memory {
            return Err(verify_out_of_memory());
        }
        // An empty chunk, or one after the read's verdict, reads nothing:
        // it needs no room (review of #322).
        if !chunk.is_empty() && self.failure.is_none() && !self.room(VERIFY_ROOM) {
            self.out_of_memory = true;
            return Err(verify_out_of_memory());
        }
        let progress = self.feed_checked(chunk)?;
        if self.out_of_memory {
            return Err(verify_out_of_memory());
        }
        Ok(progress)
    }

    /// Reserve and release `bytes` (a bounded stream in Wasm only):
    /// whether they could be had.
    fn room(&self, bytes: usize) -> bool {
        !(self.bounded && crate::combine::room::RESERVED)
            || crate::strip::reserve_and_release(bytes)
    }

    fn check_cancel(&self) -> Result<(), EngineError> {
        if self.cancelled.load(Ordering::SeqCst) {
            Err(EngineError::Cancelled)
        } else {
            Ok(())
        }
    }

    fn feed_inner(&mut self, chunk: &[u8]) -> Result<Progress, EngineError> {
        self.check_cancel()?;
        if self.failure.is_none() && !chunk.is_empty() {
            self.transport_push(Some(chunk))?;
        }
        Ok(self.progress())
    }

    fn validate_header_complete(&self) -> bool {
        self.header_only()
            && matches!(&self.body, Body::Sequence { framer, .. } if framer.header_done())
    }

    fn progress(&self) -> Progress {
        match &self.body {
            Body::Sequence { framer, .. } if self.header_only() && framer.header_done() => {
                Progress::Complete
            }
            _ if self.failure.is_some() => Progress::Complete,
            _ => Progress::NeedMore,
        }
    }

    /// Route bytes through the transport (`None` = end of input).
    fn transport_push(&mut self, chunk: Option<&[u8]>) -> Result<(), EngineError> {
        // Validate is header-only: once the header block has ended, later
        // bytes are not decoded or framed (no gzip body checks, no R10), on
        // every entry point alike.
        if self.validate_header_complete() {
            return Ok(());
        }
        if let Transport::Sniff(buffer) = &mut self.transport {
            // In a bounded stream, a chunk that decides the transport by
            // itself is routed in place (pushed as the buffer would have
            // been: the same bytes in one piece), not copied. An unbounded
            // stream copies it as before, so its allocations, and so the
            // heap other calls' reserved rooms meet in Wasm, are unchanged.
            if let Some(c) = chunk.filter(|c| self.bounded && buffer.is_empty() && c.len() >= 2) {
                self.transport = if c.starts_with(&gzip::MAGIC) {
                    Transport::Gzip(self.gzip_decoder()?)
                } else {
                    Transport::Plain
                };
                return self.transport_push(Some(c));
            }
            if let Some(c) = chunk {
                if self.bounded && buffer.try_grow(c.len()).is_err() {
                    self.out_of_memory = true;
                    return Ok(());
                }
                buffer.extend_from_slice(c);
                if buffer.len() < 2 {
                    return Ok(());
                }
            }
            let buffer = std::mem::take(buffer);
            self.transport = if buffer.starts_with(&gzip::MAGIC) {
                Transport::Gzip(self.gzip_decoder()?)
            } else {
                Transport::Plain
            };
            if !buffer.is_empty() {
                self.transport_push(Some(&buffer))?;
            }
            if chunk.is_none() {
                return self.transport_push(None);
            }
            return Ok(());
        }
        let mut transport = std::mem::replace(&mut self.transport, Transport::Plain);
        let result = match &mut transport {
            Transport::Plain => match chunk {
                Some(c) => self.body_push(Some(c)),
                None => self.body_push(None),
            },
            Transport::Gzip(decoder) => match chunk {
                Some(c) => {
                    // The sink stops the decoder once a Validate header block
                    // has ended, so the rest of this chunk is not decoded.
                    let mut sink = |piece: &[u8]| -> Result<(), Option<EngineError>> {
                        // A bounded stream that ran out of memory decodes
                        // no further.
                        if self.validate_header_complete() || self.out_of_memory {
                            return Err(None);
                        }
                        self.body_push(Some(piece)).map_err(Some)
                    };
                    match decoder.push(c, &mut sink) {
                        Ok(()) => Ok(()),
                        Err(PushError::Sink(None)) => Ok(()),
                        Err(PushError::Sink(Some(e))) => Err(e),
                        // A gzip error past a Validate header block concerns
                        // body bytes only: not part of a header-only verdict.
                        Err(PushError::Gzip(_)) if self.validate_header_complete() => Ok(()),
                        Err(PushError::Gzip(g)) => {
                            self.fail(Diagnostic::new(g.code, g.message));
                            Ok(())
                        }
                    }
                }
                None => match decoder.finish() {
                    Ok(()) => self.body_push(None),
                    Err(g) => {
                        self.fail(Diagnostic::new(g.code, g.message));
                        Ok(())
                    }
                },
            },
            Transport::Sniff(_) => unreachable!(),
        };
        self.transport = transport;
        result
    }

    /// A gzip decoder, its memory allocated fallibly (Tools#310). When it
    /// does not fit the read fails with the decoder's message, which
    /// [`VerifyError`] (and every binding) reports as running out of memory,
    /// never a verdict; the stream cannot be used after it (its first bytes
    /// were taken).
    fn gzip_decoder(&mut self) -> Result<Box<gzip::Decoder>, EngineError> {
        gzip::Decoder::try_new().map(Box::new).map_err(|e| {
            self.out_of_memory = self.bounded;
            self.state = StreamState::Poisoned;
            EngineError::DecoderMemory(e)
        })
    }

    fn fail(&mut self, diagnostic: Diagnostic) {
        if self.failure.is_none() {
            self.failure = Some(diagnostic);
        }
    }

    fn body_push(&mut self, chunk: Option<&[u8]>) -> Result<(), EngineError> {
        if self.failure.is_some() || self.out_of_memory {
            return Ok(());
        }
        if let Some(c) = chunk {
            self.since_check += c.len() as u64;
            if self.since_check >= 1 << 20 {
                self.since_check = 0;
                self.check_cancel()?;
            }
        }
        if let Body::Undecided(buffer) = &mut self.body {
            // In a bounded stream, a piece that decides the container by
            // itself (any piece for a named container) is framed in place:
            // the same bytes in one piece, as the buffer would have held
            // them, not copied. An unbounded stream copies it as before.
            let in_place = chunk.filter(|c| {
                self.bounded
                    && !c.is_empty()
                    && buffer.is_empty()
                    && (self.container != Container::Auto || sniff_ready(c, &mut self.sniffed))
            });
            let buffer = if let Some(c) = in_place {
                self.start_body(c);
                return self.body_push(Some(c));
            } else {
                if let Some(c) = chunk {
                    if self.bounded && buffer.try_grow(c.len()).is_err() {
                        self.out_of_memory = true;
                        return Ok(());
                    }
                    buffer.extend_from_slice(c);
                    // Only sniffing needs a start. A named container starts
                    // framing at once, as strip and SeqCol do, so a late line
                    // in the first 16 decoded bytes is found before a gzip
                    // fault after it (review of #289).
                    if self.container == Container::Auto && !sniff_ready(buffer, &mut self.sniffed)
                    {
                        return Ok(());
                    }
                }
                std::mem::take(buffer)
            };
            self.start_body(&buffer);
            if !buffer.is_empty() {
                self.body_push(Some(&buffer))?;
            }
            if chunk.is_none() {
                return self.body_push(None);
            }
            return Ok(());
        }
        let metadata_limit = self
            .engine
            .inner
            .limits
            .get(LimitKind::MetadataBytes)
            .unwrap_or(u64::MAX);
        let memory_limit = self
            .engine
            .inner
            .limits
            .get(LimitKind::InMemoryDecompressedBytes)
            .unwrap_or(u64::MAX);
        let mut failure = None;
        match &mut self.body {
            Body::Sequence { framer, scan, .. } => {
                let mut sink = |part: Part<'_>| scan.part(&part);
                let pushed = framer.push(chunk, &mut sink);
                if framer.out_of_memory() || scan.out_of_memory() {
                    // Not a verdict: a bounded stream's memory ran out.
                    self.out_of_memory = true;
                } else if let Err(FramingError {
                    code,
                    message,
                    line,
                }) = pushed
                {
                    let mut d = Diagnostic::new(code, message);
                    if let Some(line) = line {
                        d = d.at_line(line);
                    }
                    failure = Some(d);
                }
            }
            Body::Metadata { buffer, .. } => {
                if let Some(c) = chunk {
                    if self.bounded && buffer.try_grow(c.len()).is_err() {
                        self.out_of_memory = true;
                        return Ok(());
                    }
                    buffer.extend_from_slice(c);
                    // Both limits count the buffered bytes, so of the two
                    // the one crossed at the earlier byte is reported
                    // (metadata_bytes when the same byte crosses both),
                    // however the input is split (Tools#319).
                    let held = buffer.len() as u64;
                    if held > metadata_limit
                        && (held <= memory_limit || metadata_limit <= memory_limit)
                    {
                        failure = Some(Diagnostic::new(
                            Code::LimitMetadataBytes,
                            format!(
                                "Metadata input exceeds the {} MiB size limit",
                                metadata_limit >> 20
                            ),
                        ));
                    } else if held > memory_limit {
                        failure = Some(Diagnostic::new(
                            Code::LimitDecompressed,
                            format!(
                                "Buffered input exceeds the in-memory limit of {memory_limit} bytes"
                            ),
                        ));
                    }
                }
            }
            Body::Undecided(_) => unreachable!(),
        }
        if let Some(d) = failure {
            self.fail(d);
        }
        Ok(())
    }

    /// Decide the container (sniffed from `start`, the decoded input's
    /// start, when it is `Auto`) and set up the body that reads it.
    fn start_body(&mut self, start: &[u8]) {
        let container = match self.container {
            Container::Auto => sniff(start),
            other => other,
        };
        self.container = container;
        let limits = &self.engine.inner.limits;
        let header_only = self.header_only();
        let hashed = self.op == Operation::Verify;
        let bounded = self.bounded;
        self.body = match container.kind() {
            Some(kind) => Body::Sequence {
                kind,
                framer: Box::new({
                    let framer = Framer::new(
                        kind,
                        limits.get(LimitKind::HeaderBytes).unwrap_or(u64::MAX),
                        limits.get(LimitKind::HeaderLines).unwrap_or(u64::MAX),
                    )
                    .with_memory_limit(
                        limits
                            .get(LimitKind::InMemoryDecompressedBytes)
                            .unwrap_or(u64::MAX),
                    );
                    let framer = if bounded {
                        framer.fallible_memory()
                    } else {
                        framer
                    };
                    // Validate is header-only (decision of 2026-11-28),
                    // unless it was asked for the whole input.
                    if header_only {
                        framer.header_only()
                    } else {
                        framer
                    }
                }),
                // Only Verify reads the digest.
                scan: Box::new({
                    let scan = Scan::with_digest(kind, hashed);
                    if bounded {
                        scan.fallible_memory()
                    } else {
                        scan
                    }
                }),
            },
            None => Body::Metadata {
                json: container == Container::MetadataJson,
                buffer: Vec::new(),
            },
        };
    }

    /// End of input for [`Engine::scan_sequence`]: the raw scan instead of a
    /// report.
    fn finish_scan(self) -> Result<Result<Box<Scan>, Diagnostic>, EngineError> {
        if self.bounded {
            return Err(bounded_misuse());
        }
        self.finish_scan_checked().map_err(|e| match e {
            VerifyError::Engine(e) => e,
            VerifyError::OutOfMemory(message) => EngineError::Internal { message },
        })
    }

    /// [`Verifier::finish_scan`] of either kind of stream.
    fn finish_scan_checked(mut self) -> Result<Result<Box<Scan>, Diagnostic>, VerifyError> {
        if matches!(self.state, StreamState::Poisoned) {
            return Err(VerifyError::Engine(EngineError::State {
                message: "the stream failed internally and cannot be used".into(),
            }));
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.check_cancel()?;
            if self.failure.is_none() {
                self.transport_push(None)?;
            }
            if self.out_of_memory {
                return Err(verify_out_of_memory());
            }
            if let Some(failure) = self.failure.take() {
                return Ok(Err(failure));
            }
            match std::mem::replace(&mut self.body, Body::Undecided(Vec::new())) {
                Body::Sequence { mut scan, .. } => {
                    scan.finish();
                    if self.bounded && scan.out_of_memory() {
                        return Err(verify_out_of_memory());
                    }
                    Ok(Ok(scan))
                }
                _ => Err(VerifyError::Engine(EngineError::Internal {
                    message: "a sequence stream ended without a framed body".into(),
                })),
            }
        }));
        match result {
            Ok(r) => r,
            Err(payload) => Err(VerifyError::Engine(EngineError::Internal {
                message: panic_message(&payload),
            })),
        }
    }

    /// End of input: the report, and the sequence scan it read (`None` for
    /// a metadata container). One read serves both.
    pub(crate) fn finish_keeping_scan(mut self) -> Result<(Report, Option<KeptScan>), EngineError> {
        self.keep_scan = true;
        let report = self.finish_report()?;
        Ok((report, self.kept.take()))
    }

    /// End of input: evaluate and return the report. A bounded stream
    /// ([`Verifier::bounded`]) ends with [`Verifier::try_finish`] instead:
    /// here it is [`EngineError::State`].
    pub fn finish(mut self) -> Result<Report, EngineError> {
        self.finish_report()
    }

    /// [`Verifier::finish`] of a bounded stream ([`Verifier::bounded`]):
    /// memory that runs out (at the end of the input, or evaluating the
    /// record) is [`VerifyError::OutOfMemory`]. The report is
    /// [`Verifier::finish`]'s whenever memory suffices.
    pub fn try_finish(mut self) -> Result<Report, VerifyError> {
        if !self.bounded {
            return Err(VerifyError::Engine(EngineError::State {
                message: "Verifier::try_finish on a stream that is not bounded".into(),
            }));
        }
        if matches!(self.state, StreamState::Poisoned) {
            return Err(VerifyError::Engine(EngineError::State {
                message: "the stream failed internally and cannot be used".into(),
            }));
        }
        if self.out_of_memory || !self.room(VERIFY_ROOM) {
            return Err(verify_out_of_memory());
        }
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<Report, VerifyError> {
            self.check_cancel()?;
            if self.failure.is_none() && !self.validate_header_complete() {
                self.transport_push(None)?;
            }
            // The scan's last directive line is decoded now (fallibly), so
            // the room below counts every directive (review of #322).
            if self.failure.is_none() {
                if let Body::Sequence { scan, .. } = &mut self.body {
                    scan.finish();
                    self.out_of_memory |= scan.out_of_memory();
                }
            }
            if self.out_of_memory {
                return Err(verify_out_of_memory());
            }
            let room = self.evaluation_room();
            if !self.room(room) {
                return Err(VerifyError::OutOfMemory(format!(
                    "memory ran out reserving room to read the header block ({room} bytes); use \
                     a host with more memory"
                )));
            }
            let schema = self.bounded.then(crate::combine::room::SchemaRoom::arm);
            let report = self.evaluate();
            if let Some(bytes) = schema.as_ref().and_then(|s| s.fault()) {
                return Err(VerifyError::OutOfMemory(format!(
                    "memory ran out reserving room to check the record ({bytes} bytes); use a \
                     host with more memory"
                )));
            }
            Ok(report)
        }));
        match result {
            Ok(r) => r,
            Err(payload) => Err(VerifyError::Engine(EngineError::Internal {
                message: panic_message(&payload),
            })),
        }
    }

    /// The room [`Verifier::try_finish`] reserves before it evaluates a
    /// bounded stream in Wasm (0 otherwise): for the record read from the
    /// header block or the metadata it holds, by their size, nodes and
    /// numbers' exponents (combine's allowances for a metadata read). A
    /// read that failed is reported as it is, with no record.
    fn evaluation_room(&self) -> usize {
        if !(self.bounded && crate::combine::room::RESERVED) || self.failure.is_some() {
            return 0;
        }
        let engine = &self.engine;
        match &self.body {
            Body::Sequence { kind, scan, .. } => engine
                .held_header_room(*kind, &scan.header)
                .saturating_add(scan.directive_bytes().saturating_mul(PER_DIRECTIVE_BYTE)),
            Body::Metadata { buffer, .. } => engine.held_metadata_room(buffer),
            Body::Undecided(buffer) => {
                let container = match self.container {
                    Container::Auto => sniff(buffer),
                    other => other,
                };
                match container.kind() {
                    Some(kind) => engine.plain_header_room(kind, buffer),
                    None => engine.held_metadata_room(buffer),
                }
            }
        }
    }

    fn finish_report(&mut self) -> Result<Report, EngineError> {
        if self.bounded {
            return Err(bounded_misuse());
        }
        if matches!(self.state, StreamState::Poisoned) {
            return Err(EngineError::State {
                message: "the stream failed internally and cannot be used".into(),
            });
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.check_cancel()?;
            // A Validate read whose header block has ended is final as it is:
            // the host may have stopped reading there (Progress::Complete), so
            // the input's end, and with it the gzip trailer, is not required.
            if self.failure.is_none() && !self.validate_header_complete() {
                self.transport_push(None)?;
            }
            Ok(self.evaluate())
        }));
        match result {
            Ok(r) => r,
            Err(payload) => Err(EngineError::Internal {
                message: panic_message(&payload),
            }),
        }
    }

    fn evaluate(&mut self) -> Report {
        let inner = self.engine.inner.clone();
        let mut ev = Evaluation::new(self.op, inner.provenance.clone());
        let container = if self.container == Container::Auto {
            Container::MetadataYaml
        } else {
            self.container
        };
        ev.container = container;
        if let Some(failure) = self.failure.take() {
            if self.keep_scan {
                let kind = match &self.body {
                    Body::Sequence { kind, .. } => Some(*kind),
                    _ => self.container.kind(),
                };
                if kind.is_some() || self.container == Container::Auto {
                    self.kept = Some((kind, Err(failure.clone())));
                }
            }
            ev.add(failure);
            ev.block_after(Layer::Framing);
            return ev.finish();
        }
        match std::mem::replace(&mut self.body, Body::Undecided(Vec::new())) {
            Body::Sequence { kind, mut scan, .. } => {
                scan.finish();
                evaluate_sequence(&inner, &mut ev, kind, &scan);
                if self.keep_scan {
                    self.kept = Some((Some(kind), Ok(scan)));
                }
            }
            Body::Metadata { json, buffer } => evaluate_metadata(&inner, &mut ev, json, &buffer),
            Body::Undecided(buffer) => {
                // The input ended before sniffing was decided: decide now.
                let container = if self.container == Container::Auto {
                    sniff(&buffer)
                } else {
                    self.container
                };
                ev.container = container;
                match container.kind() {
                    Some(kind) => {
                        let limits = &inner.limits;
                        let mut framer = Framer::new(
                            kind,
                            limits.get(LimitKind::HeaderBytes).unwrap_or(u64::MAX),
                            limits.get(LimitKind::HeaderLines).unwrap_or(u64::MAX),
                        )
                        .with_memory_limit(
                            limits
                                .get(LimitKind::InMemoryDecompressedBytes)
                                .unwrap_or(u64::MAX),
                        );
                        let mut scan = Scan::with_digest(kind, self.op == Operation::Verify);
                        let mut sink = |part: Part<'_>| scan.part(&part);
                        let result = framer
                            .push(Some(&buffer), &mut sink)
                            .and_then(|()| framer.push(None, &mut sink));
                        if let Err(FramingError {
                            code,
                            message,
                            line,
                        }) = result
                        {
                            let mut d = Diagnostic::new(code, message);
                            if let Some(line) = line {
                                d = d.at_line(line);
                            }
                            if self.keep_scan {
                                self.kept = Some((Some(kind), Err(d.clone())));
                            }
                            ev.add(d);
                            ev.block_after(Layer::Framing);
                            return ev.finish();
                        }
                        scan.finish();
                        evaluate_sequence(&inner, &mut ev, kind, &scan);
                        if self.keep_scan {
                            self.kept = Some((Some(kind), Ok(Box::new(scan))));
                        }
                    }
                    None => evaluate_metadata(
                        &inner,
                        &mut ev,
                        container == Container::MetadataJson,
                        &buffer,
                    ),
                }
            }
        }
        ev.finish()
    }
}

/// Leading blank bytes container sniffing looks through, at most, before
/// it calls the content YAML; it sees no more of the input than this.
pub(crate) const SNIFF_LIMIT: usize = 1 << 16;

/// Whether `buffer`, the start of the decoded input, is enough to sniff its
/// container whatever comes next: 16 bytes for the prefixes, and up to the
/// first byte that is not blank (JSON may follow blank lines), or
/// [`SNIFF_LIMIT`] bytes. So the result never depends on how the input was
/// split (review of #289). `scanned` is how much of `buffer` earlier calls
/// found blank, so a buffer growing in small pieces is scanned once.
pub(crate) fn sniff_ready(buffer: &[u8], scanned: &mut usize) -> bool {
    if buffer.len() >= SNIFF_LIMIT {
        return true;
    }
    if buffer.len() < 16 {
        return false;
    }
    let bom = if buffer.starts_with(b"\xef\xbb\xbf") {
        3
    } else {
        0
    };
    let from = (*scanned).max(bom);
    if buffer[from..]
        .iter()
        .any(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    {
        return true;
    }
    *scanned = buffer.len();
    false
}

/// Sniff a container from the first decompressed bytes (never the name).
fn sniff(start: &[u8]) -> Container {
    let start = &start[..start.len().min(SNIFF_LIMIT)];
    let body = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(start);
    if body.starts_with(b";~") || body.starts_with(b">") || body.starts_with(b";") {
        return Container::Fasta;
    }
    if body.starts_with(b"##gff-version") {
        return Container::Gff3;
    }
    if body.starts_with(b"#~") || body.starts_with(b"H\t") || body.starts_with(b"S\t") {
        return Container::Gfa;
    }
    let trimmed: &[u8] = {
        let skip = body
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            .count();
        &body[skip..]
    };
    if trimmed.starts_with(b"{") || trimmed.starts_with(b"[") {
        return Container::MetadataJson;
    }
    Container::MetadataYaml
}

struct Evaluation {
    op: Operation,
    layers: Vec<LayerResult>,
    diagnostics: Vec<Diagnostic>,
    selection: Option<Selection>,
    checksum: Option<ChecksumResult>,
    metadata: Option<Value>,
    provenance: Provenance,
    container: Container,
    run: [bool; 7],
}

impl Evaluation {
    fn new(op: Operation, provenance: Provenance) -> Evaluation {
        let layers = Layer::ALL
            .iter()
            .map(|l| LayerResult {
                layer: *l,
                status: LayerStatus::Pass,
                not_run_reason: None,
            })
            .collect();
        let mut ev = Evaluation {
            op,
            layers,
            diagnostics: Vec::new(),
            selection: None,
            checksum: None,
            metadata: None,
            provenance,
            container: Container::Auto,
            run: [false; 7],
        };
        ev.not_run(
            Layer::Model,
            NotRunReason::OutsideEngineScope("model".into()),
        );
        if op == Operation::Validate {
            ev.not_run(Layer::Checksum, NotRunReason::NotRequested);
        }
        ev
    }

    fn ran(&mut self, layer: Layer) {
        self.run[layer.index()] = true;
    }

    fn not_run(&mut self, layer: Layer, reason: NotRunReason) {
        let entry = &mut self.layers[layer.index()];
        if entry.status == LayerStatus::Pass && !self.run[layer.index()] {
            entry.status = LayerStatus::NotRun;
            entry.not_run_reason = Some(reason);
        }
    }

    fn block_after(&mut self, layer: Layer) {
        for later in Layer::ALL
            .iter()
            .filter(|l| **l > layer && **l != Layer::Model)
        {
            self.not_run(*later, NotRunReason::BlockedBy(layer));
        }
    }

    fn add(&mut self, d: Diagnostic) {
        let index = d.layer.index();
        self.run[index] = true;
        if d.severity == Severity::Error {
            let status = if d.code.starts_with("LIMIT.") {
                LayerStatus::Limit
            } else if d.code == "V4.unsupported-version" || d.code == "NOTRUN.outside-profile" {
                LayerStatus::Unsupported
            } else {
                LayerStatus::Fail
            };
            let entry = &mut self.layers[index];
            let rank = |s: LayerStatus| match s {
                LayerStatus::Limit => 4,
                LayerStatus::Unsupported => 3,
                LayerStatus::Fail => 2,
                LayerStatus::NotRun => 1,
                LayerStatus::Pass => 0,
            };
            if rank(status) > rank(entry.status) || entry.status == LayerStatus::NotRun {
                entry.status = status;
                entry.not_run_reason = None;
            }
        }
        self.diagnostics.push(d);
    }

    fn has_error(&self, layer: Layer) -> bool {
        matches!(
            self.layers[layer.index()].status,
            LayerStatus::Fail | LayerStatus::Limit | LayerStatus::Unsupported
        )
    }

    fn finish(mut self) -> Report {
        // Layers that never ran and were not given a reason.
        for layer in Layer::ALL {
            let i = layer.index();
            if !self.run[i] && self.layers[i].status == LayerStatus::Pass {
                // A layer with nothing to check for this container passes only
                // if it is not required; mark it not-run with a scope reason.
                if matches!(
                    self.container,
                    Container::MetadataYaml | Container::MetadataJson
                ) && matches!(layer, Layer::Framing | Layer::Checksum)
                {
                    self.layers[i].status = LayerStatus::NotRun;
                    self.layers[i].not_run_reason =
                        Some(NotRunReason::OutsideEngineScope("metadata-file".into()));
                }
            }
        }
        // Diagnostics are reported in pipeline order (stable within a layer).
        self.diagnostics.sort_by_key(|d| d.layer);
        let required: Vec<Layer> = match (self.op, self.container) {
            (_, Container::MetadataYaml | Container::MetadataJson) => {
                vec![Layer::Yaml, Layer::Selection, Layer::Schema]
            }
            (Operation::Validate, _) => vec![
                Layer::Framing,
                Layer::Yaml,
                Layer::Selection,
                Layer::Schema,
                Layer::Family,
            ],
            (Operation::Verify, _) => {
                vec![
                    Layer::Framing,
                    Layer::Yaml,
                    Layer::Selection,
                    Layer::Schema,
                    Layer::Family,
                    Layer::Checksum,
                ]
            }
        };
        let status = |l: Layer| self.layers[l.index()].status;
        let outcome = if self.layers.iter().any(|l| l.status == LayerStatus::Limit) {
            Outcome::Limit
        } else if status(Layer::Selection) == LayerStatus::Unsupported {
            Outcome::Unsupported
        } else if self.layers.iter().any(|l| l.status == LayerStatus::Fail) {
            Outcome::Invalid
        } else if required.iter().any(|l| status(*l) == LayerStatus::NotRun) {
            let missing: Vec<&str> = required
                .iter()
                .filter(|l| status(**l) == LayerStatus::NotRun)
                .map(|l| l.as_str())
                .collect();
            self.diagnostics.push(Diagnostic::new(
                Code::NotRunRequiredLayer,
                format!("required layer(s) did not run: {}", missing.join(", ")),
            ));
            Outcome::Invalid
        } else {
            Outcome::Valid
        };
        Report {
            outcome,
            layers: self.layers,
            diagnostics: self.diagnostics,
            selection: self.selection,
            checksum: self.checksum,
            metadata: self.metadata,
            provenance: self.provenance,
            container: self.container,
        }
    }
}

/// `header_text`: the YAML text of one header line, or an R6 failure.
#[allow(clippy::result_large_err)]
fn header_text(line: &[u8], prefix: &[u8]) -> Result<String, Diagnostic> {
    let mut body = &line[prefix.len()..];
    while let Some((last, rest)) = body.split_last() {
        if *last == b'\n' || *last == b'\r' {
            body = rest;
        } else {
            break;
        }
    }
    let text = std::str::from_utf8(body).map_err(|e| {
        let position = e.valid_up_to();
        Diagnostic::new(
            Code::R6InvalidUtf8,
            format!(
                "'utf-8' codec can't decode byte 0x{:02x} in position {position}: invalid start byte",
                body.get(position).copied().unwrap_or(0)
            ),
        )
    })?;
    if text.contains(['\u{85}', '\u{2028}', '\u{2029}']) {
        return Err(Diagnostic::new(
            Code::R6YamlLineBreak,
            "FHR header lines must not contain U+0085, U+2028, or U+2029",
        ));
    }
    Ok(text.to_owned())
}

fn evaluate_sequence(inner: &Inner, ev: &mut Evaluation, kind: Kind, scan: &Scan) {
    ev.ran(Layer::Framing);
    let prefix = kind.prefix();
    if scan.header.is_empty() {
        ev.add(Diagnostic::new(
            Code::InputNoHeader,
            format!(
                "No {} FHR metadata header found",
                String::from_utf8_lossy(prefix)
            ),
        ));
        ev.block_after(Layer::Framing);
        return;
    }
    // Metadata from the same byte lines that are hashed.
    let mut texts = Vec::with_capacity(scan.header.len());
    let mut header_failure = None;
    for (line, number) in &scan.header {
        match header_text(line, prefix) {
            Ok(text) => texts.push(text),
            Err(d) => {
                header_failure = Some(d.at_line(*number));
                break;
            }
        }
    }
    let record = match header_failure {
        Some(d) => {
            ev.add(d);
            None
        }
        None => load_record(inner, ev, &texts.join("\n"), false, Some(&scan.header)),
    };
    match &record {
        Some(record) => evaluate_record(inner, ev, record, Some(kind)),
        None => {
            for layer in [Layer::Selection, Layer::Schema, Layer::Family] {
                ev.not_run(layer, NotRunReason::BlockedBy(Layer::Yaml));
            }
        }
    }
    if kind == Kind::Gff3 {
        if let Some(record) = &record {
            if inner.selector.record_header_type(record) == "FHGFF3" {
                // The v1.0.0 taxon forms apply only under the selected
                // FHGFF3 2.0 contract (specs/020 R-07).
                let v1_forms = ev
                    .selection
                    .as_ref()
                    .is_some_and(|s| family::v1_taxon_forms(&s.schema_file));
                for d in family::directive_warnings(record, &scan.directives, v1_forms) {
                    ev.add(d);
                }
            }
        }
    }
    if kind == Kind::Fasta {
        // R11 is an error only for a record that loaded, under the header
        // type selection reports and the stated version (specs/020 R-06);
        // an unloaded record or an unsupported or out-of-profile selection
        // keeps the warning.
        let error = match (&record, &ev.selection) {
            (Some(record), Some(selection))
                if inner
                    .selector
                    .raw_marker_is_error(&selection.header_type, record) =>
            {
                Some(selection.header_type.clone())
            }
            _ => None,
        };
        for d in family::record_markers(&scan.header, prefix, error.as_deref()) {
            ev.add(d);
        }
    }
    if ev.op == Operation::Verify {
        evaluate_checksum(inner, ev, scan, prefix, record.as_ref());
    }
}

fn load_record(
    inner: &Inner,
    ev: &mut Evaluation,
    text: &str,
    json: bool,
    header: Option<&Vec<(Vec<u8>, u64)>>,
) -> Option<Value> {
    ev.ran(Layer::Yaml);
    let limits = inner.limits.yaml();
    let loaded = if json {
        crate::json::load(text, limits)
    } else {
        yaml::load(text, limits)
    };
    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            let mut d = Diagnostic::new(e.code, e.message);
            if let Some(line) = e.line {
                // YAML line k is header line k of the block.
                let file_line = header
                    .and_then(|h| h.get(line.saturating_sub(1) as usize))
                    .map(|(_, n)| *n)
                    .unwrap_or(line);
                d = d.at_line(file_line);
            }
            ev.add(d);
            return None;
        }
    };
    let Some(record @ Value::Object(_)) = loaded.value else {
        ev.add(Diagnostic::new(
            Code::InputNotObject,
            "FHR metadata must be an object with string keys",
        ));
        return None;
    };
    if let Some((path, _)) = loaded.non_finite {
        let kind = inner.selector.record_header_type(&record);
        ev.add(
            Diagnostic::new(
                Code::R13NonFinite,
                format!("{kind}: {path} is not a finite number (FORMAT.md R13)"),
            )
            .at_pointer(dotted_to_pointer(&path)),
        );
        ev.metadata = Some(record);
        return None;
    }
    ev.metadata = Some(record.clone());
    Some(record)
}

fn dotted_to_pointer(path: &str) -> String {
    let mut out = String::new();
    let mut current = String::new();
    let mut chars = path.chars().peekable();
    let flush = |out: &mut String, current: &mut String| {
        if !current.is_empty() {
            out.push('/');
            out.push_str(&current.replace('~', "~0").replace('/', "~1"));
            current.clear();
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '.' => flush(&mut out, &mut current),
            '[' => {
                flush(&mut out, &mut current);
                let index: String = chars.by_ref().take_while(|c| *c != ']').collect();
                out.push('/');
                out.push_str(&index);
            }
            c => current.push(c),
        }
    }
    flush(&mut out, &mut current);
    out
}

fn evaluate_record(inner: &Inner, ev: &mut Evaluation, record: &Value, kind: Option<Kind>) {
    evaluate_record_mode(inner, ev, record, kind, None);
}

fn evaluate_record_mode(
    inner: &Inner,
    ev: &mut Evaluation,
    record: &Value,
    kind: Option<Kind>,
    document_schema: Option<&serde_json::Value>,
) {
    // Where memory only grows (Wasm), a call may have armed room for the
    // checks (`combine::room::SchemaRoom`): skipped when it does not fit,
    // and the caller reports that instead of this report.
    if !crate::combine::room::schema_fits(|| Some(crate::combine::check_room(record))) {
        return;
    }
    let selector = &inner.selector;
    ev.ran(Layer::Selection);
    let (warnings, choice) = selector.select_record_and_warn(record);
    for (rule, message) in warnings {
        let code = match rule {
            "V6" => Code::V6Fhr1Citation,
            "V7" => Code::V7DraftContract,
            "V8" => Code::V8EarlierMajor,
            _ => Code::V5NearMiss,
        };
        ev.add(Diagnostic::new(code, message).at_pointer("/schema"));
    }
    let (header_type, file) = match choice {
        Choice::Selected {
            header_type,
            release,
            file,
            rule,
            draft,
        } => {
            let digest = selector
                .bundle()
                .digests
                .get(&file)
                .cloned()
                .unwrap_or_default();
            ev.selection = Some(Selection {
                header_type: header_type.clone(),
                release,
                schema_file: file.clone(),
                schema_sha256: digest,
                rule,
                draft,
            });
            (header_type, file)
        }
        Choice::Unsupported { message, .. } => {
            ev.add(Diagnostic::new(Code::V4Unsupported, message).at_pointer("/schema"));
            ev.not_run(Layer::Schema, NotRunReason::BlockedBy(Layer::Selection));
            if let Some(kind) = kind {
                family_checks(inner, ev, record, kind, None);
            }
            return;
        }
        Choice::OutsideProfile {
            release, message, ..
        } => {
            ev.add(Diagnostic::new(Code::NotRunOutsideProfile, message).at_pointer("/schema"));
            ev.not_run(Layer::Schema, NotRunReason::OutsideProfile(release));
            return;
        }
    };
    ev.ran(Layer::Schema);
    let document = inner
        .schemas
        .document(&file)
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    if let Some(expected) = document_schema {
        if expected != &document {
            ev.add(Diagnostic::new(
                Code::SchemaEvaluation,
                format!("caller-selected contract does not match bundled validator {file}"),
            ));
            return;
        }
    }
    // The schema, then R4: one diagnostic per non-canonical checksum where
    // the contract states it by `pattern`, the first one otherwise
    // (specs/020 T029).
    for d in inner
        .schemas
        .check_record(&file, &header_type, record, document_schema.is_some())
    {
        ev.add(d);
    }
    if header_type == "FHT" {
        match schema::check_fht_completeness(record, selector.profile().consumer_exact_integer_bits)
        {
            schema::C1::Ok => {}
            schema::C1::Fail(d) | schema::C1::Limit(d) => ev.add(d),
        }
    }
    // Whether the selected contract states R14 by `pattern` (T027).
    let by_pattern = inner.schemas.states_r14_by_pattern(&file);
    if let Some(kind) = kind {
        family_checks(inner, ev, record, kind, Some((&document, by_pattern)));
    } else {
        ev.ran(Layer::Family);
        for d in family::link_warnings_under(record, &document, by_pattern) {
            ev.add(d);
        }
    }
}

fn family_checks(
    inner: &Inner,
    ev: &mut Evaluation,
    record: &Value,
    kind: Kind,
    schema: Option<(&serde_json::Value, bool)>,
) {
    ev.ran(Layer::Family);
    let header_type = inner.selector.record_header_type(record);
    let fht = inner.selector.shared_fht_available();
    if let Some(d) = family::check_container(kind, &header_type, fht) {
        ev.add(d);
    }
    if let Some((schema, by_pattern)) = schema {
        for d in family::link_warnings_under(record, schema, by_pattern) {
            ev.add(d);
        }
    }
    let _ = ev.has_error(Layer::Family);
}

fn evaluate_checksum(
    inner: &Inner,
    ev: &mut Evaluation,
    scan: &Scan,
    prefix: &[u8],
    record: Option<&Value>,
) {
    ev.ran(Layer::Checksum);
    let mut result = ChecksumResult::default();
    if scan.candidate_count() != 1 {
        ev.add(Diagnostic::new(
            Code::R2ChecksumLines,
            "Expected exactly one scalar checksum header line",
        ));
        ev.checksum = Some(result);
        return;
    }
    let (line, number) = scan.checksum_line().expect("one candidate");
    let stated = header_text(line, prefix)
        .ok()
        .and_then(|text| yaml::load(&text, inner.limits.yaml()).ok())
        .and_then(|loaded| loaded.value)
        .and_then(|value| match value {
            Value::Object(items) if items.len() == 1 && items[0].0 == "checksum" => {
                match &items[0].1 {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                }
            }
            _ => None,
        });
    let header_value = record
        .and_then(|r| r.get("checksum"))
        .and_then(Value::as_str);
    let consistent = match (&stated, record) {
        (Some(s), Some(_)) => header_value == Some(s.as_str()),
        (Some(_), None) => true, // the full header did not load; its own layer reports that
        (None, _) => false,
    };
    if let Some((computed, covered)) = scan.computed() {
        result.computed = Some(computed);
        result.covered_bytes = covered;
    }
    result.stated = stated.clone();
    if !consistent {
        ev.add(
            Diagnostic::new(
                Code::R5ChecksumIncomplete,
                "The checksum header line must contain the complete checksum value as a single-line scalar",
            )
            .at_line(number),
        );
        ev.checksum = Some(result);
        return;
    }
    if !checksum::checksum_line_is_strict(&line[prefix.len()..]) {
        ev.add(
            Diagnostic::new(
                Code::R5ChecksumContent,
                "The checksum header line must hold only the checksum value: 44 canonical base64 characters, optionally \
                 quoted, with no comment, tag, tab or other text (FAIR-bioHeaders-Specification docs/FORMAT.md R4 and R5)",
            )
            .at_line(number),
        );
        ev.checksum = Some(result);
        return;
    }
    let matches = result.computed.is_some() && result.computed == stated;
    result.matches = Some(matches);
    if !matches {
        ev.add(Diagnostic::new(
            Code::R3ChecksumMismatch,
            "Checksum verification failed",
        ));
    }
    ev.checksum = Some(result);
}

fn evaluate_metadata(inner: &Inner, ev: &mut Evaluation, json: bool, buffer: &[u8]) {
    ev.container = if json {
        Container::MetadataJson
    } else {
        Container::MetadataYaml
    };
    let text = match std::str::from_utf8(buffer) {
        Ok(text) => text,
        Err(e) => {
            ev.ran(Layer::Yaml);
            ev.add(Diagnostic::new(
                Code::R6InvalidUtf8,
                format!(
                    "'utf-8' codec can't decode byte 0x{:02x} in position {}: invalid start byte",
                    buffer.get(e.valid_up_to()).copied().unwrap_or(0),
                    e.valid_up_to()
                ),
            ));
            ev.block_after(Layer::Yaml);
            return;
        }
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match load_record(inner, ev, text, json, None) {
        Some(record) => evaluate_record(inner, ev, &record, None),
        None => ev.block_after(Layer::Yaml),
    }
}
