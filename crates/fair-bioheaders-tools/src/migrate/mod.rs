// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `migrate`: one FHR 2.x, FHP 1.x or FHGFF3 1.x record to FHR 3.0, FHP 2.0
//! or FHGFF3 2.0 (Specification v1.0.0), as specs/020
//! `contracts/migrate.md` defines it. Section numbers (M1, M2, ...) below
//! are that contract's.
//!
//! # P8 and P9
//!
//! This module is the record transform (specs/020 P8, tasks T050 to T054):
//! the options and their validation (M2, M6), the precondition and refusal
//! (M3, M4), the already-current rules (M3.3), the caller's operations and
//! edits (M6), the record-level automatic changes A1 to A4' and A6' (M5),
//! the ledger (M8), the needs report (M7), the result document (M9), the
//! codes (M11) and the path helpers `check_paths` and `AtomicOutput`
//! (M13.1). It works on the source's engine [`Report`] (the record, its
//! selection, its diagnostics and, for a file, its checksum layer).
//!
//! **Files and streams (P9, task T055)** are in `file.rs`: the entry points
//! [`Engine::migrate_bytes`], [`Engine::migrate_path`] and
//! [`Engine::migrate_stream`] read the input (plain, gzip or BGZF) in two
//! passes (M12), call `prepare` before the input is opened and
//! `migrate_record` on the source's engine report (`Verify` for a file,
//! `Validate` for metadata), write the header through the `combine` stamp
//! path (A5, A6, M5.1, M5.3) or the metadata document through the YAML or
//! JSON writer (A7), decide step 9 (the returned ledger entry), and check
//! the written output (M10.1). `style.rs` is the side scan that lists the
//! comments and block scalars a rewrite drops (M5.1).
//!
//! # Public surface
//!
//! The module was `#[doc(hidden)]` through P8 and became visible in P9.
//! David's decision on T054a item 19 (2026-12-23): its public surface is
//! documented before it is relied on. The list below is exhaustive and is
//! the same as `contracts/migrate.md` M13.1 "Public items"; anything not
//! listed is crate-private, or `#[doc(hidden)]` and not part of the API.
//! Every public struct and enum is `#[non_exhaustive]` (STABILITY.md
//! section 8), and every public function runs under the engine's panic
//! guard.
//!
//! - Entry points on [`Engine`]: [`Engine::migrate_bytes`],
//!   [`Engine::migrate_path`], [`Engine::migrate_stream`].
//! - Options: [`MigrateOptions`] (fields `operations`, `edits`, `ledger`,
//!   `check_only`, `label`; [`MigrateOptions::from_json`]),
//!   [`PatchOperation`], [`Edit`], [`Pointer`] ([`Pointer::parse`],
//!   [`Pointer::as_str`], [`Pointer::tokens`], [`Pointer::is_root`],
//!   `FromStr`, `Display`) and [`parse_patch`].
//! - Ledger: [`Ledger`] ([`Ledger::from_sources`],
//!   [`Ledger::from_sources_with`], [`Ledger::from_json`],
//!   [`Ledger::from_json_with`], [`Ledger::merge`], [`Ledger::insert`],
//!   [`Ledger::lookup`], [`Ledger::entries`], [`Ledger::to_json`],
//!   [`Ledger::rewrite_json`]), [`LedgerEntry`] (fields `file`,
//!   `header_type`, `old`, `new`; [`LedgerEntry::new`],
//!   [`LedgerEntry::is_identity`]) and [`LedgerSource`] (fields `source`,
//!   `document`; [`LedgerSource::new`]).
//! - Result: [`Migration`] (fields `status`, `output`, `source`, `target`,
//!   `checksum_before`, `checksum_verified`, `checksum_after`, `changes`,
//!   `needs`, `source_warnings`, `warnings`, `diagnostics`,
//!   `ledger_entry`, `output_bytes`; [`Migration::refused_by_limit`],
//!   [`Migration::to_json`]); with all their fields public, [`Target`],
//!   [`Change`], [`Need`], [`Suggestion`] and [`SuggestedOperation`]; and
//!   the vocabularies
//!   [`MigrateStatus`], [`UsageCode`], [`NeedReason`], [`ChangeKind`] and
//!   [`OperationName`] (each with `as_str` and `Display`).
//! - Files and streams: [`PathMigration`] (field `migration`;
//!   [`PathMigration::commit`]), [`MigrateStream`]
//!   ([`MigrateStream::with_output_budget`], [`MigrateStream::hash`],
//!   [`MigrateStream::end_hash`], [`MigrateStream::write`],
//!   [`MigrateStream::finish`]) and [`MigratePhase`] (`Write {
//!   output_bytes }`, `Done`).
//! - Paths: [`MigratePaths`] (fields `input`, `output`, `report`,
//!   `ledgers`, `patch`; [`MigratePaths::new`]), [`check_paths`] and
//!   [`AtomicOutput`] ([`AtomicOutput::create`],
//!   [`AtomicOutput::write_all`], [`AtomicOutput::commit`]).
//! - Errors: [`MigrateError`] (variants `Usage`, `OutOfMemory`, `Engine`;
//!   [`MigrateError::usage_code`], [`MigrateError::engine_error`],
//!   [`MigrateError::out_of_memory_message`], [`MigrateError::to_json`],
//!   and for bindings
//!   [`MigrateError::bad_options`], [`MigrateError::out_of_memory`],
//!   [`MigrateError::out_of_memory_after`]; `Display`, `std::error::Error`
//!   and `From<EngineError>`) and the opaque
//!   [`ErrorContext`].
//!
//! Not API: `Migration::to_json_value`, `MigrateError::to_json_value`
//! (for the C ABI's `camelCase` document) and `vocabularies` (for the
//! registry snapshot) are public only so that sibling crates and tests can
//! reach them, and are `#[doc(hidden)]`. The M9 document's `container`,
//! `compression` and `operations_applied` are not `Migration` fields in
//! the API (T054a item 9: private until a consumer needs them); read them
//! from [`Migration::to_json`].

mod file;
mod ledger;
mod limits;
mod needs;
mod paths;
mod pointer;
mod style;

pub use file::{MigratePhase, MigrateStream, PathMigration};
pub use ledger::{Ledger, LedgerEntry, LedgerSource};
pub use paths::{AtomicOutput, MigratePaths, check_paths};
pub use pointer::{Edit, PatchOperation, Pointer};

use crate::diagnostics::Code;
use crate::engine::{Container, Engine, EngineError, LimitKind};
use crate::report::{Diagnostic, Layer, LayerStatus, Outcome, Report, Selection, Severity};
use crate::value::Value;
use crate::yaml::{LoadError, YamlLimits};
use pointer::ApplyError;

/// The `report_version` of the M9 document.
pub(crate) const REPORT_VERSION: &str = "1.0";

macro_rules! vocabulary {
    (
        $(#[$meta:meta])*
        $vis:vis $name:ident { $( $(#[$vmeta:meta])* $variant:ident => $text:literal ),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        $vis enum $name { $( $(#[$vmeta])* $variant ),* }

        impl $name {
            /// Every value, in declaration order (append-only, M11.2).
            pub(crate) const ALL: &'static [$name] = &[ $( $name::$variant ),* ];

            /// The value as the documents write it.
            pub fn as_str(self) -> &'static str {
                match self { $( $name::$variant => $text ),* }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

vocabulary! {
    /// The status of a migration (M3). `usage-error` and `error` are not
    /// statuses of a migration: they are [`MigrateError`]s, written in the
    /// error document (M9.2).
    pub MigrateStatus {
        /// Valid under the target contract and (P9) written. Exit 0.
        Migrated => "migrated",
        /// Already current; nothing applies (M3.3). Exit 0.
        Unchanged => "unchanged",
        /// The working record still violates the target contract (M7). Exit 3.
        NeedsInput => "needs-input",
        /// The input cannot be migrated as given (M4). Exit 1, or 4 when a
        /// `LIMIT.*` diagnostic decided it.
        Refused => "refused",
    }
}

vocabulary! {
    /// A usage error's code (M6.5, append-only).
    pub UsageCode {
        /// The options are wrong on their own.
        BadOptions => "bad-options",
        /// A patch operation is malformed.
        BadOperation => "bad-operation",
        /// `move` or `copy`.
        UnsupportedOperation => "unsupported-operation",
        /// The root pointer, `/schemaVersion`, or `/checksum` of a file input.
        ReservedPointer => "reserved-pointer",
        /// A pointer that does not resolve.
        PointerNotFound => "pointer-not-found",
        /// A failed `test`.
        TestFailed => "test-failed",
        /// A ledger document that does not read.
        BadLedger => "bad-ledger",
        /// Two ledger entries with one `old` and different `new`.
        LedgerConflict => "ledger-conflict",
        /// JSON-LD or microdata.
        UnsupportedContainer => "unsupported-container",
        /// The profile has no target contract for the header type.
        NoTarget => "no-target",
        /// Operations that change an already-current record.
        AlreadyCurrent => "already-current",
        /// Two named paths are the same file.
        SameFile => "same-file",
    }
}

vocabulary! {
    /// `needs[].reason` (M7.1, append-only).
    pub NeedReason {
        /// A blank string value.
        BlankValue => "blank-value",
        /// A blank string list item.
        BlankItem => "blank-item",
        /// A pattern on a non-blank string not covered by another reason.
        ValueForm => "value-form",
        /// `minItems` on an author list.
        EmptyAuthorList => "empty-author-list",
        /// An author without `name`.
        AuthorNameMissing => "author-name-missing",
        /// `taxon` without `uri`.
        TaxonUriMissing => "taxon-uri-missing",
        /// A `taxon.uri` of an unlisted form.
        TaxonUriForm => "taxon-uri-form",
        /// An author `uri` of the wrong kind for its `nameType`.
        AuthorIdNameType => "author-id-name-type",
        /// A link outside the R14 pattern or `format: uri`.
        LinkForm => "link-form",
        /// An FHR `schema` that is not a FAIR-bioHeaders citation (V5).
        SchemaNotFairBioheaders => "schema-not-fair-bioheaders",
        /// A non-canonical parent checksum with no ledger match (M4.1).
        ParentChecksumNonCanonical => "parent-checksum-non-canonical",
        /// A decimal the writer would round (M5.2).
        NumberNotRepresentable => "number-not-representable",
        /// Any other target-contract error.
        SchemaError => "schema-error",
    }
}

vocabulary! {
    /// `changes[].kind` (M5, M5.1, append-only).
    pub ChangeKind {
        /// A caller operation or edit.
        Operation => "operation",
        /// A1.
        Schema => "schema",
        /// A2.
        SchemaVersion => "schemaVersion",
        /// A3.
        TaxonUri => "taxon-uri",
        /// A4.
        ParentChecksum => "parent-checksum",
        /// A4'.
        ParentChecksumRecoded => "parent-checksum-recoded",
        /// A5 (P9).
        HeaderRewritten => "header-rewritten",
        /// A6 (P9).
        Checksum => "checksum",
        /// A6'.
        ChecksumKept => "checksum-kept",
        /// A7 (P9).
        DocumentRewritten => "document-rewritten",
        /// M5.1 (P9).
        MarkerEscaped => "marker-escaped",
        /// M5.1 (P9).
        BlockScalarRequoted => "block-scalar-requoted",
        /// M5.1 (P9).
        CommentRemoved => "comment-removed",
        /// M5.1 (P9).
        BomRemoved => "bom-removed",
    }
}

vocabulary! {
    /// `changes[].op` of an `operation` change (M9).
    pub OperationName {
        /// RFC 6902 `add`.
        Add => "add",
        /// RFC 6902 `replace`.
        Replace => "replace",
        /// RFC 6902 `remove`, or the edit `remove`.
        Remove => "remove",
        /// RFC 6902 `test`.
        Test => "test",
        /// The edit `set`.
        Set => "set",
    }
}

vocabulary! {
    /// The input's compression (the document's `compression`, M9).
    /// Crate-private with the `Migration` field it types (T054a item 9);
    /// its values are in the vocabulary snapshot (`migrateCompression`).
    pub(crate) Compression {
        /// Not compressed.
        Plain => "plain",
        /// gzip.
        Gzip => "gzip",
        /// BGZF (blocked gzip).
        Bgzf => "bgzf",
    }
}

vocabulary! {
    /// `error.kind` of the error document (M9.2, append-only).
    pub(crate) ErrorKind {
        /// A usage error (M6.5).
        Usage => "usage",
        /// An I/O failure.
        Io => "io",
        /// Memory ran out (M12).
        OutOfMemory => "out-of-memory",
        /// An internal error.
        Internal => "internal",
    }
}

/// The closed vocabularies of the migrate documents (M11.2), for the
/// committed snapshot (`diagnostics.snapshot.json`). Not part of the API.
#[doc(hidden)]
pub fn vocabularies() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut statuses: Vec<&'static str> = MigrateStatus::ALL.iter().map(|s| s.as_str()).collect();
    statuses.extend(["usage-error", "error"]);
    vec![
        ("migrateStatus", statuses),
        (
            "migrateUsageCodes",
            UsageCode::ALL.iter().map(|c| c.as_str()).collect(),
        ),
        (
            "migrateNeedReasons",
            NeedReason::ALL.iter().map(|c| c.as_str()).collect(),
        ),
        (
            "migrateChangeKinds",
            ChangeKind::ALL.iter().map(|c| c.as_str()).collect(),
        ),
        (
            "migrateOperationNames",
            OperationName::ALL.iter().map(|c| c.as_str()).collect(),
        ),
        (
            "migrateErrorKinds",
            ErrorKind::ALL.iter().map(|c| c.as_str()).collect(),
        ),
        (
            "migrateCompression",
            Compression::ALL.iter().map(|c| c.as_str()).collect(),
        ),
    ]
}

/// A failed call (M6.5, M9.2). Never a status of a migration.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum MigrateError {
    /// M6.5; exit 2.
    #[non_exhaustive]
    Usage {
        /// The usage code.
        code: UsageCode,
        /// The pointer concerned, when there is one.
        pointer: Option<String>,
        /// Informative message.
        message: String,
        /// Where the call had got to, for the error document's `source`,
        /// `container` and `compression` (M9.2).
        context: ErrorContext,
    },
    /// M12; never an abort; exit 1.
    #[non_exhaustive]
    OutOfMemory {
        /// Informative message.
        message: String,
        /// Where the call had got to (M9.2), as for a usage error.
        context: ErrorContext,
    },
    /// I/O, state, internal; exit 1. (An engine `InvalidArgument` is the
    /// usage error `bad-options` instead.)
    #[non_exhaustive]
    Engine {
        /// The engine's error.
        error: EngineError,
        /// Where the call had got to (M9.2), as for a usage error.
        context: ErrorContext,
    },
}

impl MigrateError {
    pub(crate) fn usage(
        code: UsageCode,
        pointer: Option<String>,
        message: impl Into<String>,
    ) -> MigrateError {
        MigrateError::Usage {
            code,
            pointer,
            message: message.into(),
            context: ErrorContext::default(),
        }
    }

    /// Memory ran out (M12), before anything was read (no context): for a
    /// binding that runs out handing a result on.
    pub fn out_of_memory(message: impl Into<String>) -> MigrateError {
        MigrateError::OutOfMemory {
            message: message.into(),
            context: ErrorContext::default(),
        }
    }

    /// The usage error `bad-options` with no pointer (M6.5): for a
    /// binding's argument that never reaches the engine as a value (an
    /// unknown container number, a path that is empty, holds NUL or is not
    /// a path on this OS).
    pub fn bad_options(message: impl Into<String>) -> MigrateError {
        MigrateError::usage(UsageCode::BadOptions, None, message)
    }

    /// Memory ran out (M12) after `migration` was decided, while a binding
    /// was handing it to its caller. The error document keeps what the
    /// call had read (`source`, `container`, `compression`; M9.2), like
    /// every other error of the call.
    pub fn out_of_memory_after(message: impl Into<String>, migration: &Migration) -> MigrateError {
        MigrateError::out_of_memory(message).with_context(migration)
    }

    /// An engine error (I/O, state, internal; an invalid argument becomes
    /// `bad-options`).
    pub(crate) fn engine(error: EngineError) -> MigrateError {
        MigrateError::from(error)
    }

    /// The engine error, for an I/O, state or internal error (an invalid
    /// argument is `bad-options`, not an engine error).
    pub fn engine_error(&self) -> Option<&EngineError> {
        match self {
            MigrateError::Engine { error, .. } => Some(error),
            _ => None,
        }
    }

    /// The message of an out-of-memory error, without the
    /// `"out of memory: "` that `Display` puts before it; `None` for any
    /// other error. For a binding that needs the text or its length, such
    /// as Wasm, which reserves room before it writes the error.
    pub fn out_of_memory_message(&self) -> Option<&str> {
        match self {
            MigrateError::OutOfMemory { message, .. } => Some(message),
            _ => None,
        }
    }

    fn context_mut(&mut self) -> &mut ErrorContext {
        match self {
            MigrateError::Usage { context, .. }
            | MigrateError::OutOfMemory { context, .. }
            | MigrateError::Engine { context, .. } => context,
        }
    }

    /// The migration the call had got to (its `source`, M9.2), when the
    /// error carries one: for a binding that sizes the error document
    /// before building it (Wasm, which reserves its room first). Not part
    /// of the stable API.
    #[doc(hidden)]
    pub fn context_migration(&self) -> Option<&Migration> {
        self.context().0.as_deref()
    }

    fn context(&self) -> &ErrorContext {
        match self {
            MigrateError::Usage { context, .. }
            | MigrateError::OutOfMemory { context, .. }
            | MigrateError::Engine { context, .. } => context,
        }
    }

    /// The same error with the source the call had read (M9.2: `source`
    /// is filled when selection had run), whatever its kind.
    pub(crate) fn with_context(mut self, m: &Migration) -> MigrateError {
        {
            let context = self.context_mut();
            if context.0.is_none() {
                context.0 = Some(Box::new(m.seen()));
            }
        }
        self
    }

    /// Record the input's compression in the error's context (when it
    /// has one: selection had run).
    pub(crate) fn with_compression(mut self, compression: Option<Compression>) -> MigrateError {
        if let ErrorContext(Some(seen)) = self.context_mut() {
            seen.compression = compression;
        }
        self
    }

    /// The usage code, for a usage error (the bindings' `code`).
    pub fn usage_code(&self) -> Option<UsageCode> {
        match self {
            MigrateError::Usage { code, .. } => Some(*code),
            _ => None,
        }
    }

    fn kind(&self) -> ErrorKind {
        match self {
            MigrateError::Usage { .. } => ErrorKind::Usage,
            MigrateError::OutOfMemory { .. } => ErrorKind::OutOfMemory,
            MigrateError::Engine {
                error: EngineError::Io { .. },
                ..
            } => ErrorKind::Io,
            MigrateError::Engine {
                error: EngineError::DecoderMemory(_),
                ..
            } => ErrorKind::OutOfMemory,
            MigrateError::Engine { .. } => ErrorKind::Internal,
        }
    }

    /// The M9.2 error document (`snake_case`): every top-level key of the
    /// M9 document, `status` `usage-error` or `error`, and `error`.
    pub fn to_json(&self, engine: &Engine) -> String {
        self.to_json_value(engine).to_string()
    }

    /// [`MigrateError::to_json`] as a JSON value, for a binding that
    /// re-keys the document (the C ABI's `camelCase`) without a text round
    /// trip. Not part of the stable API.
    #[doc(hidden)]
    pub fn to_json_value(&self, engine: &Engine) -> serde_json::Value {
        let (code, pointer, message) = match self {
            MigrateError::Usage {
                code,
                pointer,
                message,
                ..
            } => (Some(code.as_str()), pointer.clone(), message.clone()),
            _ => (None, None, self.to_string()),
        };
        let status = if matches!(self, MigrateError::Usage { .. }) {
            "usage-error"
        } else {
            "error"
        };
        let mut document = match self.context() {
            ErrorContext(Some(seen)) => seen.document(engine),
            ErrorContext(None) => Migration::new(MigrateStatus::Refused).document(engine),
        };
        document["status"] = status.into();
        document["error"] = serde_json::json!({
            "kind": self.kind().as_str(),
            "code": code,
            "pointer": pointer,
            // The message alone: `code` already names the usage code.
            "message": message,
        });
        document
    }
}

impl std::fmt::Display for MigrateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MigrateError::Usage { code, message, .. } => write!(f, "{code}: {message}"),
            MigrateError::OutOfMemory { message, .. } => write!(f, "out of memory: {message}"),
            MigrateError::Engine { error, .. } => error.fmt(f),
        }
    }
}

impl std::error::Error for MigrateError {}

/// Where a call that failed had got to: the source it had read, for the
/// error document (M9.2; empty when the call failed before selection).
/// Opaque; written by [`MigrateError::to_json`].
#[derive(Clone, Debug, Default)]
pub struct ErrorContext(Option<Box<Migration>>);

/// An engine error as a migrate error. An invalid argument is the
/// caller's input (an input that is a directory, not a regular file, not
/// seekable, or replaced during the call), so it is the usage error
/// `bad-options` (exit 2), never an internal error: the bindings' return
/// code (C `FH_E_INVALID_ARGUMENT`), the document and the CLI's exit agree.
impl From<EngineError> for MigrateError {
    fn from(error: EngineError) -> MigrateError {
        match error {
            EngineError::DecoderMemory(m) => MigrateError::out_of_memory(m.to_string()),
            EngineError::InvalidArgument { message } => MigrateError::bad_options(message),
            other => MigrateError::Engine {
                error: other,
                context: ErrorContext::default(),
            },
        }
    }
}

/// Options of one migration (M2).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct MigrateOptions {
    /// The caller's RFC 6902 operations, applied first, in order (M6.1).
    pub operations: Vec<PatchOperation>,
    /// The CLI's `--set`/`--set-json`/`--remove`, applied after
    /// `operations` (M6.3).
    pub edits: Vec<Edit>,
    /// The ledgers to read; the engine merges them (M8.1).
    pub ledger: Vec<LedgerSource>,
    /// Dry run: decide the status and report, produce no output.
    pub check_only: bool,
    /// Written as `file` in the returned ledger entry; never opened.
    pub label: Option<String>,
}

impl MigrateOptions {
    /// Empty options.
    #[cfg(test)]
    pub(crate) fn new() -> MigrateOptions {
        MigrateOptions::default()
    }

    /// Parse the bindings' options document (M2: `operations`, `edits`,
    /// `ledger`, `check_only`, `label`; `snake_case`). Errors are usage
    /// errors (`bad-options`; a malformed operation is `bad-operation`).
    ///
    /// The document is at most `metadata_bytes`. Its scalars are held to
    /// `metadata_bytes` too, not `scalar_bytes`: a ledger's text is one
    /// string of it (M12). The operation and edit values are held to the
    /// record limits when they apply (`LIMIT.*`, M12). Runs under the
    /// engine's panic guard (M13.1).
    pub fn from_json(engine: &Engine, json: &[u8]) -> Result<MigrateOptions, MigrateError> {
        MigrateOptions::from_json_in_steps(engine, json, &mut |_| true)
    }

    /// [`MigrateOptions::from_json`], calling `step` with the document's
    /// members once they are read, before the options are built from them:
    /// a binding that reserves room (Wasm) plans it from the values. When
    /// `step` returns false the call is out of memory (the binding has its
    /// own failure).
    pub(crate) fn from_json_in_steps(
        engine: &Engine,
        json: &[u8],
        step: Step<'_>,
    ) -> Result<MigrateOptions, MigrateError> {
        crate::engine::guard(|| MigrateOptions::from_json_unguarded(engine, json, step))
    }

    /// One member of the options document (`operations`, `edits` or
    /// `ledger`) given as its own JSON text, as a binding's argument (the
    /// PyO3 `Engine.migrate`). The text is read on its own, under the same
    /// limits as a whole options document (M12: each part at most
    /// `metadata_bytes`, five times `yaml_nodes`, `yaml_depth` plus three),
    /// so text that is not exactly one JSON value is refused and cannot set
    /// another option. A message names the part (`key`) and counts
    /// positions from the start of its text. Errors as
    /// [`MigrateOptions::from_json`]. Not part of the stable API.
    #[doc(hidden)]
    pub fn from_part_json(
        engine: &Engine,
        key: &str,
        json: &[u8],
    ) -> Result<MigrateOptions, MigrateError> {
        MigrateOptions::from_part_json_in_steps(engine, key, json, &mut |_| true)
    }

    /// Whether `key` is a member [`MigrateOptions::from_part_json`] reads.
    pub(crate) fn is_part(key: &str) -> bool {
        matches!(key, "operations" | "edits" | "ledger")
    }

    /// [`MigrateOptions::from_part_json`] in steps, as
    /// [`MigrateOptions::from_json_in_steps`].
    pub(crate) fn from_part_json_in_steps(
        engine: &Engine,
        key: &str,
        json: &[u8],
        step: Step<'_>,
    ) -> Result<MigrateOptions, MigrateError> {
        crate::engine::guard(|| {
            let bad = |message: String| MigrateError::usage(UsageCode::BadOptions, None, message);
            if !MigrateOptions::is_part(key) {
                return Err(bad(format!("{key:?} is not a JSON-text option")));
            }
            let value = read_json(engine, json, key).map_err(|e| bad(e.message))?;
            MigrateOptions::from_members(vec![(key.to_owned(), value)], step)
        })
    }

    fn from_json_unguarded(
        engine: &Engine,
        json: &[u8],
        step: Step<'_>,
    ) -> Result<MigrateOptions, MigrateError> {
        let bad = |message: String| MigrateError::usage(UsageCode::BadOptions, None, message);
        let document =
            read_json(engine, json, "the options document").map_err(|e| bad(e.message))?;
        let Value::Object(members) = document else {
            return Err(bad("the options document is a JSON object".into()));
        };
        MigrateOptions::from_members(members, step)
    }

    /// The options of an options document's members.
    fn from_members(
        members: Vec<(String, Value)>,
        step: Step<'_>,
    ) -> Result<MigrateOptions, MigrateError> {
        if !step(&members) {
            // Without a text: the caller has its own failure.
            return Err(MigrateError::out_of_memory(String::new()));
        }
        let bad = |message: String| MigrateError::usage(UsageCode::BadOptions, None, message);
        let mut options = MigrateOptions::default();
        for (key, value) in members {
            match (key.as_str(), value) {
                ("operations", value @ Value::Array(_)) => {
                    options.operations = parse_patch_value(&value)?;
                }
                ("edits", Value::Array(items)) => {
                    for item in &items {
                        options.edits.push(parse_edit(item)?);
                    }
                }
                ("ledger", Value::Array(items)) => {
                    for item in items {
                        let source = item.get("source").and_then(Value::as_str);
                        let document = item.get("document").and_then(Value::as_str);
                        let known = matches!(&item, Value::Object(m) if m.iter().all(|(k, _)| k == "source" || k == "document"));
                        match (source, document, known) {
                            (Some(source), Some(document), true) => {
                                options.ledger.push(LedgerSource::new(source, document));
                            }
                            _ => {
                                return Err(bad(
                                    "each ledger item is {\"source\": NAME, \"document\": TEXT}"
                                        .into(),
                                ));
                            }
                        }
                    }
                }
                ("check_only", Value::Bool(b)) => options.check_only = b,
                ("label", Value::String(s)) => options.label = Some(s),
                ("label", Value::Null) => options.label = None,
                (key @ ("operations" | "edits" | "ledger" | "check_only" | "label"), _) => {
                    return Err(bad(format!("{key} has the wrong type")));
                }
                (key, _) => return Err(bad(format!("unknown option {key:?}"))),
            }
        }
        Ok(options)
    }
}

/// Called with an options document's members between reading them and
/// building the options; false stops the call.
pub(crate) type Step<'a> = &'a mut dyn FnMut(&[(String, Value)]) -> bool;

/// A document that did not read.
pub(crate) struct ReadError {
    /// Over `metadata_bytes` or one of the reader's limits (M3.1 step 1:
    /// "an options document over the limit", `bad-options`).
    pub(crate) over_limit: bool,
    pub(crate) message: String,
}

/// The reader limits of an options or patch document (M12, provisionally
/// accepted by David on T054a item 13, 2026-12-23): each document is at
/// most `metadata_bytes`; its nodes at most five times `yaml_nodes`
/// (operations plus edits are at most `yaml_nodes`, each a few nodes and
/// its value); its depth `yaml_depth` plus the three levels that wrap an
/// operation value; its scalars at most `metadata_bytes` (a ledger's text
/// is one string of the options document). The arithmetic saturates, so
/// a raised limit near `u64::MAX` cannot overflow. Operation values are
/// held to the record limits when they apply.
pub(crate) fn document_limits(engine: &Engine) -> YamlLimits {
    let record = engine.yaml_limits();
    YamlLimits {
        nodes: record.nodes.saturating_mul(5),
        depth: record.depth.saturating_add(3),
        scalar_bytes: engine.limit(LimitKind::MetadataBytes).unwrap_or(u64::MAX),
    }
}

impl From<LoadError> for ReadError {
    fn from(error: LoadError) -> ReadError {
        ReadError {
            over_limit: matches!(
                error.code,
                Code::LimitYamlNodes | Code::LimitYamlDepth | Code::LimitScalarBytes
            ),
            message: error.message,
        }
    }
}

/// Read one options or patch document with the engine's JSON reader
/// (exact numbers, duplicate keys refused, non-finite numbers refused).
fn read_json(engine: &Engine, json: &[u8], what: &str) -> Result<Value, ReadError> {
    let malformed = |message: String| ReadError {
        over_limit: false,
        message,
    };
    let cap = engine.limit(LimitKind::MetadataBytes).unwrap_or(u64::MAX);
    if json.len() as u64 > cap {
        return Err(ReadError {
            over_limit: true,
            message: format!("{what} is over the metadata_bytes limit ({cap} bytes)"),
        });
    }
    let text = std::str::from_utf8(json).map_err(|_| malformed(format!("{what} is not UTF-8")))?;
    let loaded = crate::json::load(text, document_limits(engine)).map_err(|e| {
        let error = ReadError::from(e);
        ReadError {
            message: format!("{what}: {}", error.message),
            ..error
        }
    })?;
    if let Some((path, _)) = loaded.non_finite {
        return Err(malformed(format!(
            "{what}: a number at {path} is not finite (R13)"
        )));
    }
    loaded
        .value
        .ok_or_else(|| malformed(format!("{what} is empty")))
}

/// Parse an RFC 6902 document (the subset of M6.1). Errors are usage errors:
/// `unsupported-operation` for `move` and `copy`, `bad-options` for a
/// document over the limits (M3.1 step 1), `bad-operation` otherwise. Runs
/// under the engine's panic guard (M13.1).
pub fn parse_patch(engine: &Engine, json: &[u8]) -> Result<Vec<PatchOperation>, MigrateError> {
    crate::engine::guard(|| {
        let document = read_json(engine, json, "the patch document").map_err(|e| {
            let code = if e.over_limit {
                UsageCode::BadOptions
            } else {
                UsageCode::BadOperation
            };
            MigrateError::usage(code, None, e.message)
        })?;
        parse_patch_value(&document)
    })
}

pub(crate) fn parse_patch_value(document: &Value) -> Result<Vec<PatchOperation>, MigrateError> {
    let bad = |pointer: Option<String>, message: String| {
        MigrateError::usage(UsageCode::BadOperation, pointer, message)
    };
    let Value::Array(items) = document else {
        return Err(bad(
            None,
            "a JSON Patch document is an array of operations".into(),
        ));
    };
    let mut operations = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let Value::Object(members) = item else {
            return Err(bad(None, format!("operation {i} is not an object")));
        };
        let member = |key: &str| members.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let Some(Value::String(op)) = member("op") else {
            return Err(bad(None, format!("operation {i} has no string \"op\"")));
        };
        if op == "move" || op == "copy" {
            return Err(MigrateError::usage(
                UsageCode::UnsupportedOperation,
                member("path").and_then(Value::as_str).map(str::to_owned),
                format!(
                    "{op:?} is not supported: write the value with \"add\" (contracts/migrate.md M6.1)"
                ),
            ));
        }
        let allowed: &[&str] = match op.as_str() {
            "add" | "replace" | "test" => &["op", "path", "value"],
            "remove" => &["op", "path"],
            other => return Err(bad(None, format!("operation {i}: unknown op {other:?}"))),
        };
        if let Some((key, _)) = members.iter().find(|(k, _)| !allowed.contains(&k.as_str())) {
            return Err(bad(
                None,
                format!("operation {i} ({op}): unknown member {key:?}"),
            ));
        }
        let Some(Value::String(path_text)) = member("path") else {
            return Err(bad(
                None,
                format!("operation {i} ({op}) has no string \"path\""),
            ));
        };
        let path =
            Pointer::parse(path_text).ok_or_else(|| pointer::bad_pointer(path_text, false))?;
        let value = || {
            member("value").cloned().ok_or_else(|| {
                bad(
                    Some(path_text.clone()),
                    format!("operation {i} ({op}) has no \"value\""),
                )
            })
        };
        operations.push(match op.as_str() {
            "add" => PatchOperation::Add {
                path,
                value: value()?,
            },
            "replace" => PatchOperation::Replace {
                path,
                value: value()?,
            },
            "test" => PatchOperation::Test {
                path,
                value: value()?,
            },
            _ => PatchOperation::Remove { path },
        });
    }
    Ok(operations)
}

fn parse_edit(item: &Value) -> Result<Edit, MigrateError> {
    let bad = |message: &str| MigrateError::usage(UsageCode::BadOptions, None, message.to_owned());
    let Value::Object(members) = item else {
        return Err(bad("an edit is an object"));
    };
    let member = |key: &str| members.iter().find(|(k, _)| k == key).map(|(_, v)| v);
    let Some(Value::String(path_text)) = member("path") else {
        return Err(bad("an edit has a string \"path\""));
    };
    let path = Pointer::parse(path_text).ok_or_else(|| pointer::bad_pointer(path_text, true))?;
    let only = |keys: &[&str]| members.iter().all(|(k, _)| keys.contains(&k.as_str()));
    match member("op").and_then(Value::as_str) {
        Some("set") if only(&["op", "path", "value"]) => match member("value") {
            Some(value) => Ok(Edit::Set {
                path,
                value: value.clone(),
            }),
            None => Err(bad("a set edit has a \"value\"")),
        },
        Some("remove") if only(&["op", "path"]) => Ok(Edit::Remove { path }),
        _ => Err(bad(
            "an edit is {\"op\": \"set\", \"path\", \"value\"} or {\"op\": \"remove\", \"path\"}",
        )),
    }
}

/// The target contract of a migration.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Target {
    /// FHR, FHP, FHGFF3 (or FHT for an already-current FHT record).
    pub header_type: String,
    /// The release, `v1.0.0`.
    pub release: String,
    /// The w3id URL A1 writes; for an already-current record, the record's
    /// own `schema` (`None` when it is not a string).
    pub schema: Option<String>,
    /// The contract version A2 writes (`3.0` or `2.0`).
    pub schema_version: String,
}

/// One entry of `changes[]` (M9). Which fields are set depends on `kind`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Change {
    /// The kind.
    pub kind: ChangeKind,
    /// The operation (`operation` only).
    pub op: Option<OperationName>,
    /// The pointer.
    pub pointer: Option<String>,
    /// The value before.
    pub from: Option<Value>,
    /// The value after.
    pub to: Option<Value>,
    /// `marker-escaped`: markers escaped.
    pub count: Option<u64>,
    /// `block-scalar-requoted`: the indicator.
    pub indicator: Option<String>,
    /// `comment-removed`: the 1-based line.
    pub line: Option<u64>,
    /// `comment-removed`: the comment.
    pub text: Option<String>,
    /// `header-rewritten`, `document-rewritten`.
    pub lines_before: Option<u64>,
    /// `header-rewritten`, `document-rewritten`.
    pub lines_after: Option<u64>,
    /// `header-rewritten`, `document-rewritten`.
    pub bytes_before: Option<u64>,
    /// `header-rewritten`, `document-rewritten`.
    pub bytes_after: Option<u64>,
}

impl Change {
    pub(crate) fn new(kind: ChangeKind) -> Change {
        Change {
            kind,
            op: None,
            pointer: None,
            from: None,
            to: None,
            count: None,
            indicator: None,
            line: None,
            text: None,
            lines_before: None,
            lines_after: None,
            bytes_before: None,
            bytes_after: None,
        }
    }

    fn value_change(
        kind: ChangeKind,
        pointer: &str,
        from: Option<Value>,
        to: Option<Value>,
    ) -> Change {
        let mut change = Change::new(kind);
        change.pointer = Some(pointer.to_owned());
        change.from = from;
        change.to = to;
        change
    }

    fn to_json(&self) -> serde_json::Value {
        use serde_json::json;
        let value = |v: &Option<Value>| v.as_ref().map_or(serde_json::Value::Null, Value::to_json);
        let mut out = serde_json::Map::new();
        out.insert("kind".into(), self.kind.as_str().into());
        match self.kind {
            ChangeKind::Operation => {
                out.insert("op".into(), json!(self.op.map(OperationName::as_str)));
                out.insert("pointer".into(), json!(self.pointer));
                out.insert("from".into(), value(&self.from));
                out.insert("to".into(), value(&self.to));
            }
            ChangeKind::MarkerEscaped => {
                out.insert("pointer".into(), json!(self.pointer));
                out.insert("count".into(), json!(self.count));
            }
            ChangeKind::BlockScalarRequoted => {
                out.insert("pointer".into(), json!(self.pointer));
                out.insert("indicator".into(), json!(self.indicator));
            }
            ChangeKind::CommentRemoved => {
                out.insert("line".into(), json!(self.line));
                out.insert("text".into(), json!(self.text));
            }
            ChangeKind::HeaderRewritten | ChangeKind::DocumentRewritten => {
                out.insert("lines_before".into(), json!(self.lines_before));
                out.insert("lines_after".into(), json!(self.lines_after));
                out.insert("bytes_before".into(), json!(self.bytes_before));
                out.insert("bytes_after".into(), json!(self.bytes_after));
            }
            ChangeKind::BomRemoved => {}
            _ => {
                out.insert("pointer".into(), json!(self.pointer));
                out.insert("from".into(), value(&self.from));
                out.insert("to".into(), value(&self.to));
            }
        }
        serde_json::Value::Object(out)
    }
}

/// One operation of a suggestion (M7): `value` when migrate can compute it,
/// else `value_hint` (prose, never applied).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SuggestedOperation {
    /// `add`, `replace` or `remove`.
    pub op: OperationName,
    /// The pointer.
    pub path: String,
    /// The value, when computed.
    pub value: Option<Value>,
    /// What to write, when the value is the producer's to give.
    pub value_hint: Option<String>,
}

/// One alternative of a need (M7).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Suggestion {
    /// The operations that together resolve the need.
    pub operations: Vec<SuggestedOperation>,
    /// Every operation has a `value`.
    pub mechanical: bool,
    /// It drops information a reader could use.
    pub lossy: bool,
    /// It states a fact the source did not state, or needs judgement.
    pub review: bool,
}

/// One entry of `needs[]` (M7).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Need {
    /// Where.
    pub pointer: String,
    /// Why (M7.1).
    pub reason: NeedReason,
    /// The underlying diagnostic's registry code.
    pub code: &'static str,
    /// The engine's message (not part of the contract).
    pub message: String,
    /// The alternatives.
    pub suggestions: Vec<Suggestion>,
    /// The index of the default alternative, or `None`.
    pub default: Option<usize>,
    /// The alternatives as `bioheaders migrate` options.
    pub cli: Vec<String>,
}

impl Need {
    fn to_json(&self) -> serde_json::Value {
        let suggestions: Vec<serde_json::Value> = self
            .suggestions
            .iter()
            .map(|s| {
                let operations: Vec<serde_json::Value> = s
                    .operations
                    .iter()
                    .map(|o| {
                        let mut m = serde_json::Map::new();
                        m.insert("op".into(), o.op.as_str().into());
                        m.insert("path".into(), o.path.clone().into());
                        if let Some(v) = &o.value {
                            m.insert("value".into(), v.to_json());
                        }
                        if let Some(h) = &o.value_hint {
                            m.insert("value_hint".into(), h.clone().into());
                        }
                        serde_json::Value::Object(m)
                    })
                    .collect();
                serde_json::json!({
                    "operations": operations,
                    "mechanical": s.mechanical,
                    "lossy": s.lossy,
                    "review": s.review,
                })
            })
            .collect();
        serde_json::json!({
            "pointer": self.pointer,
            "reason": self.reason.as_str(),
            "code": self.code,
            "message": self.message,
            "suggestions": suggestions,
            "default": self.default,
            "cli": self.cli,
        })
    }
}

/// The result of one migration (M9).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Migration {
    /// M3.
    pub status: MigrateStatus,
    /// The migrated bytes: `Some` only for `Migrated` from `migrate_bytes`
    /// without `check_only`.
    pub output: Option<Vec<u8>>,
    /// The source's selection; `None` when it did not select.
    pub source: Option<Selection>,
    /// The target; `None` unless the source is migratable or current.
    pub target: Option<Target>,
    /// The stated checksum.
    pub checksum_before: Option<String>,
    /// Whether the checksum layer passed (always false for metadata).
    pub checksum_verified: bool,
    /// The stamped checksum (`Migrated` file input only; with
    /// `check_only`, the checksum a real run would stamp).
    pub checksum_after: Option<String>,
    /// M5, M5.1 and the caller's operations, in application order.
    pub changes: Vec<Change>,
    /// M7.
    pub needs: Vec<Need>,
    /// Warnings the source carried.
    pub source_warnings: Vec<Diagnostic>,
    /// Migrate's own warnings.
    pub warnings: Vec<Diagnostic>,
    /// Errors: the refusal, or one `MIGRATE.needs-input` per need.
    pub diagnostics: Vec<Diagnostic>,
    /// M8.3.
    pub ledger_entry: Option<LedgerEntry>,
    /// Bytes of output (`Migrated`), else 0.
    pub output_bytes: u64,
    // The next three are written to the M9 document (`container`,
    // `compression`, `operations_applied`) but are not Rust API: David's
    // T054a item 9 (2026-12-23) keeps them crate-private until a consumer
    // needs them. Read them from `to_json`.
    /// The container read (the document's `container`); `None` when
    /// sniffing did not decide it.
    pub(crate) container: Option<Container>,
    /// The input's compression; `None` before it was read.
    pub(crate) compression: Option<Compression>,
    /// Operations and edits applied.
    pub(crate) operations_applied: u64,
    /// The source record's `schema` and `schemaVersion` (the document's
    /// `source.schema`, `source.schema_version`).
    pub(crate) source_schema: Option<Value>,
    pub(crate) source_schema_version: Option<Value>,
    /// The working record the file layer writes (`Migrated` only).
    pub(crate) record: Option<Value>,
}

impl Migration {
    fn new(status: MigrateStatus) -> Migration {
        Migration {
            status,
            output: None,
            source: None,
            target: None,
            checksum_before: None,
            checksum_verified: false,
            checksum_after: None,
            changes: Vec::new(),
            needs: Vec::new(),
            source_warnings: Vec::new(),
            warnings: Vec::new(),
            diagnostics: Vec::new(),
            ledger_entry: None,
            output_bytes: 0,
            container: None,
            compression: None,
            operations_applied: 0,
            source_schema: None,
            source_schema_version: None,
            record: None,
        }
    }

    /// The source record's `schema` and `schemaVersion` values, as the
    /// document's `source.schema` and `source.schema_version` write them:
    /// for a binding that sizes the document before building it (Wasm).
    /// Not part of the stable API.
    #[doc(hidden)]
    pub fn source_record_values(&self) -> [Option<&Value>; 2] {
        [
            self.source_schema.as_ref(),
            self.source_schema_version.as_ref(),
        ]
    }

    /// What a source's report says before anything is decided: its
    /// container, selection, `schema` and `schemaVersion` (M9.2 context).
    /// What an error document keeps of `self` (M9.2): the source read.
    pub(crate) fn seen(&self) -> Migration {
        let mut seen = Migration::new(MigrateStatus::Refused);
        seen.container = self.container;
        seen.compression = self.compression;
        seen.source = self.source.clone();
        seen.source_schema = self.source_schema.clone();
        seen.source_schema_version = self.source_schema_version.clone();
        seen
    }

    fn read_from(report: &Report) -> Migration {
        let record = report.metadata.as_ref();
        let mut m = Migration::new(MigrateStatus::Refused);
        m.container = (report.container != Container::Auto).then_some(report.container);
        m.source = report.selection.clone();
        m.source_schema = record.and_then(|r| r.get("schema")).cloned();
        m.source_schema_version = record.and_then(|r| r.get("schemaVersion")).cloned();
        m
    }

    /// Whether a `LIMIT.*` diagnostic decided a refusal: exit 4, not 1
    /// (M3, M9.1).
    pub fn refused_by_limit(&self) -> bool {
        self.status == MigrateStatus::Refused
            && self
                .diagnostics
                .iter()
                .any(|d| d.code.starts_with("LIMIT."))
    }

    /// The M9 document, `snake_case` (the file form).
    pub fn to_json(&self, engine: &Engine) -> String {
        self.document(engine).to_string()
    }

    /// [`Migration::to_json`] as a JSON value, for a binding that re-keys
    /// the document (the C ABI's `camelCase`) without a text round trip.
    /// Not part of the stable API.
    #[doc(hidden)]
    pub fn to_json_value(&self, engine: &Engine) -> serde_json::Value {
        self.document(engine)
    }

    fn document(&self, engine: &Engine) -> serde_json::Value {
        use serde_json::json;
        let provenance = engine.provenance();
        let diagnostics = |list: &[Diagnostic]| -> Vec<serde_json::Value> {
            list.iter().map(diagnostic_json).collect()
        };
        let value = |v: &Option<Value>| v.as_ref().map_or(serde_json::Value::Null, Value::to_json);
        json!({
            "report_version": REPORT_VERSION,
            "operation": "migrate",
            "status": self.status.as_str(),
            "container": self.container.map(Container::as_str),
            "compression": self.compression.map(Compression::as_str),
            "source": self.source.as_ref().map(|s| json!({
                "header_type": s.header_type,
                "release": s.release,
                "rule": s.rule,
                "schema": value(&self.source_schema),
                "schema_version": value(&self.source_schema_version),
            })),
            "target": self.target.as_ref().map(|t| json!({
                "header_type": t.header_type,
                "release": t.release,
                "schema": t.schema,
                "schema_version": t.schema_version,
            })),
            "checksum": {
                "before": self.checksum_before,
                "verified": self.checksum_verified,
                "after": self.checksum_after,
            },
            "changes": self.changes.iter().map(Change::to_json).collect::<Vec<_>>(),
            "operations_applied": self.operations_applied,
            "needs": self.needs.iter().map(Need::to_json).collect::<Vec<_>>(),
            "source_warnings": diagnostics(&self.source_warnings),
            "warnings": diagnostics(&self.warnings),
            "diagnostics": diagnostics(&self.diagnostics),
            "ledger_entry": self.ledger_entry.as_ref().map(LedgerEntry::to_json),
            "output_bytes": self.output_bytes,
            "error": null,
            "provenance": {
                "engine_version": provenance.engine_version,
                "abi_version": provenance.abi_version,
                "bundle_id": provenance.bundle_id,
                "bundle_manifest_sha256": provenance.bundle_manifest_sha256,
                "spec_commit": provenance.spec_commit,
                "profile_id": provenance.profile_id,
                "profile_sha256": provenance.profile_sha256,
            },
        })
    }
}

/// A diagnostic in the flattened `snake_case` form of the Wasm
/// `api::diagnostic` (M9).
fn diagnostic_json(d: &Diagnostic) -> serde_json::Value {
    serde_json::json!({
        "severity": d.severity.as_str(),
        "code": d.code,
        "rule": d.rule,
        "layer": d.layer.as_str(),
        "message": d.message,
        "header_line": d.location.header_line,
        "byte_offset": d.location.byte_offset,
        "byte_len": d.location.byte_len,
        "json_pointer": d.location.json_pointer,
    })
}

/// What [`prepare`] decided from the options alone (M3.1 step 1).
#[derive(Debug)]
pub(crate) struct Prepared {
    /// The merged ledger (M8.1).
    pub(crate) ledger: Ledger,
}

/// M3.1 step 1: the options that are wrong on their own, decided before the
/// input is opened (P9 calls this first): too many operations and edits,
/// the root pointer and `/schemaVersion`, overlapping edits, and the
/// ledgers (read and merged; a conflict is `ledger-conflict`).
pub(crate) fn prepare(engine: &Engine, options: &MigrateOptions) -> Result<Prepared, MigrateError> {
    let count = (options.operations.len() + options.edits.len()) as u64;
    let nodes = engine.limit(LimitKind::YamlNodes).unwrap_or(u64::MAX);
    if count > nodes {
        return Err(MigrateError::usage(
            UsageCode::BadOptions,
            None,
            format!("{count} operations and edits are over the yaml_nodes limit ({nodes})"),
        ));
    }
    let paths = options
        .operations
        .iter()
        .map(PatchOperation::path)
        .chain(options.edits.iter().map(Edit::path));
    for path in paths {
        if path.is_root() || path.tokens().first().is_some_and(|t| t == "schemaVersion") {
            return Err(MigrateError::usage(
                UsageCode::ReservedPointer,
                Some(path.as_str().to_owned()),
                if path.is_root() {
                    "the root pointer \"\" is reserved: migrate is not a record replacement"
                        .to_owned()
                } else {
                    format!(
                        "{} is reserved: migrate writes schemaVersion itself (A2)",
                        path.as_str()
                    )
                },
            ));
        }
    }
    pointer::validate_edits(&options.edits)?;
    let cap = engine.limit(LimitKind::MetadataBytes).unwrap_or(u64::MAX);
    let mut ledger = Ledger::new();
    for source in &options.ledger {
        if source.document.len() as u64 > cap {
            return Err(MigrateError::usage(
                UsageCode::BadLedger,
                None,
                format!(
                    "{}: over the metadata_bytes limit ({cap} bytes)",
                    source.source
                ),
            ));
        }
        ledger.merge(Ledger::from_json_with(
            engine,
            source.document.as_bytes(),
            &source.source,
        )?)?;
    }
    Ok(Prepared { ledger })
}

/// How the source's selected contract relates to the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceKind {
    /// FHR 2.x, FHP 1.x, FHGFF3 1.x.
    Migratable,
    /// FHR 3.x, FHP 2.x, FHGFF3 2.x, or FHT (M3.3).
    Current,
    /// FHR 1 (V6 or a release citation).
    Fhr1,
    /// A draft contract (V7).
    Draft,
    /// No selection (V4, outside the profile, or the record did not read).
    Unselected,
}

fn contract_of(engine: &Engine, file: &str) -> Option<(String, u64)> {
    let (kind, version) = engine.selector().bundle().contracts.get(file)?;
    let major = version.split('.').next()?.parse().ok()?;
    Some((kind.clone(), major))
}

fn source_kind(engine: &Engine, selection: Option<&Selection>) -> SourceKind {
    let Some(selection) = selection else {
        return SourceKind::Unselected;
    };
    if selection.draft || selection.rule == "V7" {
        return SourceKind::Draft;
    }
    if selection.rule == "V6" {
        return SourceKind::Fhr1;
    }
    match contract_of(engine, &selection.schema_file) {
        Some((kind, major)) => match (kind.as_str(), major) {
            ("FHR", 1) => SourceKind::Fhr1,
            ("FHR", 2) | ("FHP" | "FHGFF3", 1) => SourceKind::Migratable,
            ("FHR", m) if m >= 3 => SourceKind::Current,
            ("FHP" | "FHGFF3", m) if m >= 2 => SourceKind::Current,
            ("FHT", _) => SourceKind::Current,
            _ => SourceKind::Unselected,
        },
        None => SourceKind::Unselected,
    }
}

/// The target contract version of a header type (M1).
fn target_version(header_type: &str) -> Option<&'static str> {
    match header_type {
        "FHR" => Some("3.0"),
        "FHP" | "FHGFF3" => Some("2.0"),
        _ => None,
    }
}

/// The profile release (and its file) whose contract for `header_type` is
/// the target contract; `None` under a profile without one (`python`,
/// `test-narrow`: `no-target`).
fn target_release(engine: &Engine, header_type: &str) -> Option<(String, String)> {
    let version = target_version(header_type)?;
    let selector = engine.selector();
    let bundle = selector.bundle();
    let profile = selector.profile();
    profile
        .releases
        .iter()
        .chain(std::iter::once(&profile.current_release))
        .rev()
        .find_map(|release| {
            let file = bundle.releases.get(release)?.get(header_type)?;
            let (kind, v) = bundle.contracts.get(file)?;
            (kind == header_type && v == version).then(|| (release.clone(), file.clone()))
        })
}

fn w3id(header_type: &str, release: &str) -> String {
    format!(
        "https://w3id.org/fair-bioheaders/{}/{release}",
        header_type.to_ascii_lowercase()
    )
}

/// M4.1: a value of the canonical shape apart from its unused bits (44
/// characters of the standard base64 alphabet, the last `=`), re-encoded
/// canonically (the same 32-byte digest). `None` for any other value.
pub(crate) fn recode_checksum(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    if bytes.len() != 44 || bytes[43] != b'=' {
        return None;
    }
    let mut bits: Vec<u8> = Vec::with_capacity(33);
    let mut acc: u32 = 0;
    let mut n = 0u32;
    for &b in &bytes[..43] {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            bits.push((acc >> n) as u8);
            acc &= (1 << n) - 1;
        }
    }
    // 43 sextets are 258 bits: 32 bytes and 2 unused bits.
    bits.truncate(32);
    Some(data_encoding::BASE64.encode(&bits))
}

fn is_parent_checksum(pointer: &str) -> bool {
    let tokens: Vec<&str> = pointer.split('/').collect();
    matches!(tokens.as_slice(), ["", "derivedFrom", n, "checksum"] if pointer::index(n).is_some())
}

/// The record transform (P8; the P9 boundary is in the module doc).
///
/// `report` is the source read by the engine's `Verify` (a file input) or
/// `Validate` (a metadata input) pipeline under this engine's profile, its
/// `metadata` included. `prepared` is [`prepare`]'s result for `options`.
/// The result's status follows M3.1 steps 2 to 8; step 9 and the written
/// output are P9's. Usage errors are `Err`.
pub(crate) fn migrate_record(
    engine: &Engine,
    prepared: &Prepared,
    options: &MigrateOptions,
    report: &Report,
) -> Result<Migration, MigrateError> {
    crate::engine::guard(|| {
        migrate_record_unguarded(engine, prepared, options, report, false, None)
    })
    .map_err(|e| e.with_context(&Migration::read_from(report)))
}

/// [`migrate_record`] of a file input whose held lines passed
/// `header_bytes` (M12, `held` the `LIMIT.header-bytes` diagnostic). The
/// limit is decided where M3.1 places a hard limit: a step-2 usage error
/// (`no-target`, `reserved-pointer`) and an M4 refusal (step 3) come first
/// and are returned as they are; anything later (M3.3, a step-5 usage
/// error, needs) is refused with the limit alone, with the checksum,
/// source and target fields filled as for any other result (T054a item 21;
/// the order against M4 is a note for David in tasks.md).
pub(crate) fn migrate_record_held(
    engine: &Engine,
    prepared: &Prepared,
    options: &MigrateOptions,
    report: &Report,
    held: Diagnostic,
) -> Result<Migration, MigrateError> {
    crate::engine::guard(|| {
        migrate_record_unguarded(engine, prepared, options, report, false, Some(held))
    })
    .map_err(|e| e.with_context(&Migration::read_from(report)))
}

/// [`migrate_record`] of a file input's header block alone, read with
/// `Validate` once the block has ended, with its checksum taken as
/// verified: the provisional working record, whose header the file layer
/// hashes while pass 1 goes on (M12). The status is decided again from the
/// whole input's `Verify` report at the end of pass 1; this result never
/// decides one.
pub(crate) fn migrate_header_record(
    engine: &Engine,
    prepared: &Prepared,
    options: &MigrateOptions,
    report: &Report,
) -> Result<Migration, MigrateError> {
    crate::engine::guard(|| migrate_record_unguarded(engine, prepared, options, report, true, None))
        .map_err(|e| e.with_context(&Migration::read_from(report)))
}

fn migrate_record_unguarded(
    engine: &Engine,
    prepared: &Prepared,
    options: &MigrateOptions,
    report: &Report,
    trust_checksum: bool,
    held: Option<Diagnostic>,
) -> Result<Migration, MigrateError> {
    let container = report.container;
    let file_input = container.kind().is_some();
    let record = report.metadata.as_ref();
    let mut m = Migration::new(MigrateStatus::Refused);
    m.container = (container != Container::Auto).then_some(container);
    m.source = report.selection.clone();
    m.source_warnings = report.warnings().cloned().collect();
    m.source_schema = record.and_then(|r| r.get("schema")).cloned();
    m.source_schema_version = record.and_then(|r| r.get("schemaVersion")).cloned();
    if file_input {
        let checksum = report.checksum.as_ref();
        m.checksum_before = checksum.and_then(|c| c.stated.clone());
        m.checksum_verified = trust_checksum
            || (report.layer(Layer::Checksum).status == LayerStatus::Pass
                && checksum.and_then(|c| c.matches) == Some(true));
    } else {
        m.checksum_before = record
            .and_then(|r| r.get("checksum"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    let header_type = match (&report.selection, record) {
        (Some(s), _) => Some(s.header_type.clone()),
        (None, Some(r)) => Some(engine.record_header_type(r)),
        (None, None) => None,
    };

    // M3.1 step 2: no target, and `/checksum` of a file input.
    if let Some(header_type) = &header_type {
        if target_version(header_type).is_some() && target_release(engine, header_type).is_none() {
            return Err(MigrateError::usage(
                UsageCode::NoTarget,
                None,
                format!(
                    "the {} profile has no {header_type} {} contract (Specification v1.0.0) to migrate to",
                    engine.selector().profile().id,
                    target_version(header_type).unwrap_or_default()
                ),
            ));
        }
    }
    if file_input {
        let paths = options
            .operations
            .iter()
            .map(PatchOperation::path)
            .chain(options.edits.iter().map(Edit::path));
        for path in paths {
            if path.tokens().first().is_some_and(|t| t == "checksum") {
                return Err(MigrateError::usage(
                    UsageCode::ReservedPointer,
                    Some(path.as_str().to_owned()),
                    format!(
                        "{} is reserved for a file input: migrate recomputes the checksum (A6)",
                        path.as_str()
                    ),
                ));
            }
        }
    }

    // M3.1 step 3: the precondition (M4).
    let kind = source_kind(engine, report.selection.as_ref());
    if let Some(refusal) = refusal(
        engine,
        report,
        record,
        kind,
        header_type.as_deref(),
        file_input,
        trust_checksum,
    ) {
        m.diagnostics = refusal;
        return Ok(m);
    }
    let (Some(record), Some(header_type), Some(selection)) =
        (record, header_type, report.selection.as_ref())
    else {
        // `refusal` refuses every source without a record or a selection.
        return Err(MigrateError::engine(EngineError::Internal {
            message: "migrate: a source passed the precondition without a selected record".into(),
        }));
    };

    // The target, and the file the working record is checked under.
    let (target, check_file) = match kind {
        SourceKind::Migratable => {
            let (release, file) = target_release(engine, &header_type).expect("decided in step 2");
            (
                Target {
                    schema: Some(w3id(&header_type, &release)),
                    release,
                    schema_version: target_version(&header_type).unwrap_or_default().to_owned(),
                    header_type: header_type.clone(),
                },
                file,
            )
        }
        _ => {
            let version = engine
                .selector()
                .bundle()
                .contracts
                .get(&selection.schema_file)
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            (
                Target {
                    // Not rewritten (M3.3: no A1): the record's own.
                    schema: record
                        .get("schema")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    release: selection.release.clone(),
                    schema_version: version,
                    header_type: header_type.clone(),
                },
                selection.schema_file.clone(),
            )
        }
    };
    m.target = Some(target.clone());
    // M12, T054a item 21: held lines over `header_bytes` refuse whatever
    // comes after the precondition.
    if let Some(held) = held {
        return Ok(refused(m, vec![held]));
    }

    // M3.1 steps 4 and 5: the caller's operations and edits (M6), on the
    // working copy (discarded on an error: atomic). Their values count
    // toward the record limits as they apply (M12), so no composition of
    // operations can build a record deeper or larger than a reader would
    // read: over a limit, the refusal is the `LIMIT.*` diagnostic alone
    // (M3.1 step 7; see tasks.md T054a for the order against step 5).
    let count_keys = container != Container::MetadataJson;
    let limits = engine.yaml_limits();
    let mut working = record.clone();
    let mut budget = match limits::Budget::new(record, count_keys, limits) {
        Ok(budget) => budget,
        Err(limit) => return Ok(refused(m, vec![*limit])),
    };
    let applied = pointer::apply_operations(&mut working, &options.operations, &mut budget)
        .and_then(|mut changes| {
            changes.extend(pointer::apply_edits(
                &mut working,
                &options.edits,
                &mut budget,
            )?);
            Ok(changes)
        });
    let changes = match applied {
        Ok(changes) => changes,
        Err(ApplyError::Usage(e)) => return Err(e),
        Err(ApplyError::Limit(limit)) => return Ok(refused(m, vec![*limit])),
    };
    m.operations_applied = changes.len() as u64;
    let ledger = &prepared.ledger;

    if kind == SourceKind::Current {
        // M3.3: operations and edits act as tests.
        if &working != record {
            return Err(MigrateError::usage(
                UsageCode::AlreadyCurrent,
                None,
                format!(
                    "the record is already current ({} {}): the operations and edits would change it; \
                     migrate is not an editor, use combine",
                    target.header_type, target.schema_version
                ),
            ));
        }
        let relinked = relink(&mut working, ledger, false, &mut m.warnings);
        // M9: the caller's operations (no-ops here) come first.
        m.changes = changes;
        if relinked.is_empty() {
            m.status = MigrateStatus::Unchanged;
            if file_input && m.checksum_verified {
                if let Some(checksum) = &m.checksum_before {
                    m.ledger_entry = Some(LedgerEntry::new(
                        options.label.clone(),
                        header_type.clone(),
                        checksum.clone(),
                        checksum.clone(),
                    ));
                }
            }
            return Ok(m);
        }
        m.changes.extend(relinked);
    } else {
        // M5: A1 to A4' after the operations and edits.
        m.changes = changes;
        let automatic = automatic_changes(engine, &mut working, &target, ledger, &mut m.warnings);
        m.changes.extend(automatic);
    }
    if !file_input {
        // A6': the root checksum is kept and not recomputed.
        let kept = working.get("checksum").cloned();
        m.changes.push(Change::value_change(
            ChangeKind::ChecksumKept,
            "/checksum",
            kept.clone(),
            kept,
        ));
        m.warnings.push(
            Diagnostic::new(
                Code::MigrateChecksumNotRecomputed,
                "the checksum of a metadata input is kept as it is, not recomputed: combining the \
                 migrated metadata with its sequence (bioheaders combine) stamps the new checksum",
            )
            .at_pointer("/checksum"),
        );
    }

    // M3.1 step 6: an FHGM carrier.
    if header_type == "FHGFF3" && working.get(crate::fhgm::MODELS).is_some() {
        return Ok(refused(m, vec![fhgm_refusal()]));
    }
    // M3.1 step 7: the working record over a limit.
    if let Some(limit) = record_limit(engine, &working, count_keys) {
        return Ok(refused(m, vec![limit]));
    }
    // M3.1 step 8: the target contract (M7).
    let (needs, warnings) = needs::target_needs(engine, &check_file, &header_type, &working);
    if crate::combine::room::schema_skipped() {
        // Where memory only grows (Wasm), the check did not fit in the
        // room the call armed (`combine::room::SchemaRoom`): its needs are
        // incomplete, so the call is out of memory (M12), never a wrong
        // status.
        return Err(MigrateError::out_of_memory(
            "migrate: no room to check the working record against the target contract",
        ));
    }
    m.warnings.extend(warnings);
    if !needs.is_empty() {
        m.status = MigrateStatus::NeedsInput;
        m.diagnostics = needs
            .iter()
            .map(|n| {
                Diagnostic::new(
                    Code::MigrateNeedsInput,
                    format!("needs input ({}): {}", n.reason, n.message),
                )
                .at_pointer(n.pointer.clone())
            })
            .collect();
        m.needs = needs;
        return Ok(m);
    }
    m.status = MigrateStatus::Migrated;
    m.record = Some(working);
    Ok(m)
}

fn refused(mut m: Migration, diagnostics: Vec<Diagnostic>) -> Migration {
    m.status = MigrateStatus::Refused;
    m.changes.clear();
    m.warnings.clear();
    m.diagnostics = diagnostics;
    m
}

fn fhgm_refusal() -> Diagnostic {
    Diagnostic::new(
        Code::MigrateFhgmCarrier,
        "an FHGFF3 record that carries FHGM models (x-fhgm-models) is not migrated: no published FHGM \
         contract covers an FHGFF3 2.0 carrier until FHGM C1 is decided \
         (FAIR-bioHeaders-Specification#330); keep the carrier on FHGFF3 1.2",
    )
    .at_pointer(format!("/{}", crate::fhgm::MODELS))
}

/// M4: the refusal diagnostics (summary first, then the source's errors),
/// or `None` when the source may be migrated.
fn refusal(
    engine: &Engine,
    report: &Report,
    record: Option<&Value>,
    kind: SourceKind,
    header_type: Option<&str>,
    file_input: bool,
    trust_checksum: bool,
) -> Option<Vec<Diagnostic>> {
    let errors: Vec<&Diagnostic> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    // A limit outcome stands alone (exit 4).
    let limits: Vec<Diagnostic> = errors
        .iter()
        .filter(|d| d.code.starts_with("LIMIT."))
        .map(|d| (*d).clone())
        .collect();
    if !limits.is_empty() {
        return Some(limits);
    }
    if report.outcome == Outcome::Limit {
        return Some(errors.into_iter().cloned().collect());
    }
    // A file input whose record read must have a verified checksum: a
    // checksum layer that failed, or did not run (a report from another
    // pipeline than `Verify`), is not verified (M4: never restamp bytes
    // that were not verified). A file whose record did not read is
    // `source-invalid` (the checksum layer cannot run without its header).
    let verified = trust_checksum
        || (report.layer(Layer::Checksum).status == LayerStatus::Pass
            && report.checksum.as_ref().and_then(|c| c.matches) == Some(true));
    let checksum_failed = file_input && record.is_some() && !verified;
    let fhgm = header_type == Some("FHGFF3")
        && record.is_some_and(|r| r.get(crate::fhgm::MODELS).is_some());
    let others: Vec<&Diagnostic> = errors
        .iter()
        .copied()
        .filter(|d| d.layer != Layer::Checksum)
        .collect();
    // M4.1: a migratable source whose only errors are non-canonical parent
    // checksums goes on; every R4 of the source is found here, since the
    // engine's check under the earlier contracts stops at the first.
    let mut extra_r4: Vec<Diagnostic> = Vec::new();
    let mut invalid = !others.is_empty();
    if let (true, SourceKind::Migratable, Some(record), Some(selection)) =
        (invalid, kind, record, report.selection.as_ref())
    {
        let all = engine
            .schemas()
            .document(&selection.schema_file)
            .map(|schema| crate::schema::all_non_canonical_checksums(record, schema))
            .unwrap_or_default();
        let only_parents = others.iter().all(|d| {
            d.code == "R4.non-canonical-checksum"
                && d.location
                    .json_pointer
                    .as_deref()
                    .is_some_and(is_parent_checksum)
        });
        // A checksum failure is another error: the exception does not
        // hold, and every R4 is listed.
        let excepted = !checksum_failed
            && only_parents
            && all.iter().all(|d| {
                let pointer = d.location.json_pointer.as_deref().unwrap_or_default();
                is_parent_checksum(pointer)
                    && Pointer::parse(pointer)
                        .and_then(|p| pointer::get(record, &p))
                        .and_then(Value::as_str)
                        .is_some_and(|v| recode_checksum(v).is_some())
            });
        if excepted {
            invalid = false;
        } else {
            // Refused: every R4 of the source is listed.
            for d in all {
                if !others
                    .iter()
                    .any(|o| o.code == d.code && o.location.json_pointer == d.location.json_pointer)
                {
                    extra_r4.push(d);
                }
            }
        }
    }
    let unsupported = matches!(kind, SourceKind::Fhr1 | SourceKind::Draft);
    let summary = if unsupported {
        let selection = report.selection.as_ref();
        let message = if kind == SourceKind::Draft {
            format!(
                "a draft contract ({} by rule V7) is not migrated: draft lanes are not migrated",
                selection.map_or("?", |s| s.header_type.as_str())
            )
        } else {
            "an FHR 1 record is not migrated: FHR 1 to FHR 2 is out of scope; migrate supports FHR 2.x, \
             FHP 1.x and FHGFF3 1.x sources"
                .to_owned()
        };
        Diagnostic::new(Code::MigrateUnsupportedSource, message).at_pointer("/schema")
    } else if checksum_failed {
        let message = if report.layer(Layer::Checksum).status == LayerStatus::Fail {
            "the file's checksum does not verify: migrate never writes a new checksum over bytes it \
             could not verify"
        } else {
            "the file's checksum was not verified (its checksum layer did not run: read the file \
             with the Verify pipeline): migrate never writes a new checksum over bytes it could not \
             verify"
        };
        Diagnostic::new(Code::MigrateChecksumMismatch, message)
    } else if fhgm {
        fhgm_refusal()
    } else if invalid
        || report.selection.is_none()
        || record.is_none()
        || kind == SourceKind::Unselected
    {
        Diagnostic::new(
            Code::MigrateSourceInvalid,
            source_invalid_message(engine, report, record, file_input),
        )
    } else {
        return None;
    };
    let mut out = vec![summary];
    out.extend(errors.into_iter().cloned());
    out.extend(extra_r4);
    Some(out)
}

fn source_invalid_message(
    engine: &Engine,
    report: &Report,
    record: Option<&Value>,
    file_input: bool,
) -> String {
    let mut message = match &report.selection {
        Some(s) => {
            let version = engine
                .selector()
                .bundle()
                .contracts
                .get(&s.schema_file)
                .map_or_else(String::new, |(_, v)| format!(" {v}"));
            format!(
                "the source is not valid under its own contract ({}{version}, {} by rule {})",
                s.header_type, s.release, s.rule
            )
        }
        None => "the source does not read or does not select a contract".to_owned(),
    };
    if let (Some(s), Some(record)) = (&report.selection, record) {
        // A v1.0.0 citation stating an earlier version (M4).
        let stated_major = record
            .get("schemaVersion")
            .and_then(Value::as_str)
            .and_then(|v| v.split('.').next())
            .and_then(|m| m.parse::<u64>().ok());
        let selected_major = contract_of(engine, &s.schema_file).map(|(_, m)| m);
        if let (Some(stated), Some(selected)) = (stated_major, selected_major) {
            if stated < selected {
                message.push_str(
                    "; it cites a release whose contract is newer than the version it states: cite the \
                     earlier release (or raw-main) to migrate it, or fix the record by hand",
                );
            }
        }
        if !file_input
            && report.diagnostics.iter().any(|d| {
                d.code == "R4.non-canonical-checksum"
                    && d.location.json_pointer.as_deref() == Some("/checksum")
            })
        {
            message.push_str(
                "; the root checksum is not canonical: migrate cannot recompute it for a metadata input; \
                 write the canonical spelling by hand, or run combine",
            );
        }
    }
    message
}

/// M5 A1 to A4' on the working record of a migratable source.
fn automatic_changes(
    engine: &Engine,
    working: &mut Value,
    target: &Target,
    ledger: &Ledger,
    warnings: &mut Vec<Diagnostic>,
) -> Vec<Change> {
    let mut changes = Vec::new();
    let Value::Object(members) = working else {
        return changes;
    };
    // A1: a FAIR-bioHeaders citation of the source's header type.
    let url = target.schema.clone().unwrap_or_default();
    if let Some((_, Value::String(schema))) = members.iter_mut().find(|(k, _)| k == "schema") {
        let cites = engine
            .selector()
            .parse(schema)
            .is_some_and(|(kind, _, _)| kind == target.header_type);
        if cites && *schema != url {
            let from = std::mem::replace(schema, url.clone());
            changes.push(Change::value_change(
                ChangeKind::Schema,
                "/schema",
                Some(Value::String(from)),
                Some(Value::String(url)),
            ));
        }
    }
    // A2: always.
    let version = Value::String(target.schema_version.clone());
    match members.iter_mut().find(|(k, _)| k == "schemaVersion") {
        Some((_, slot)) if *slot != version => {
            let from = std::mem::replace(slot, version.clone());
            changes.push(Change::value_change(
                ChangeKind::SchemaVersion,
                "/schemaVersion",
                Some(from),
                Some(version),
            ));
        }
        Some(_) => {}
        None => {
            pointer::insert_member(members, "schemaVersion", version.clone(), true);
            changes.push(Change::value_change(
                ChangeKind::SchemaVersion,
                "/schemaVersion",
                None,
                Some(version),
            ));
        }
    }
    // A3: identifiers.org taxonomy leading zeros.
    const TAXONOMY: &str = "https://identifiers.org/taxonomy:";
    if let Some((_, Value::Object(taxon))) = members.iter_mut().find(|(k, _)| k == "taxon") {
        if let Some((_, Value::String(uri))) = taxon.iter_mut().find(|(k, _)| k == "uri") {
            if let Some(digits) = uri.strip_prefix(TAXONOMY) {
                let trimmed = digits.trim_start_matches('0');
                if !digits.is_empty()
                    && digits.bytes().all(|b| b.is_ascii_digit())
                    && digits.starts_with('0')
                    && !trimmed.is_empty()
                {
                    let new = format!("{TAXONOMY}{trimmed}");
                    let from = std::mem::replace(uri, new.clone());
                    changes.push(Change::value_change(
                        ChangeKind::TaxonUri,
                        "/taxon/uri",
                        Some(Value::String(from)),
                        Some(Value::String(new)),
                    ));
                }
            }
        }
    }
    // A4 and A4'.
    changes.extend(relink(working, ledger, true, warnings));
    changes
}

/// M8.2 over every `/derivedFrom/N/checksum`. `migratable`: A4' and the
/// `MIGRATE.parent-unmapped` warning apply (not on an already-current
/// record, M3.3).
fn relink(
    working: &mut Value,
    ledger: &Ledger,
    migratable: bool,
    warnings: &mut Vec<Diagnostic>,
) -> Vec<Change> {
    let mut changes = Vec::new();
    let Some((_, Value::Array(parents))) = (match working {
        Value::Object(members) => members.iter_mut().find(|(k, _)| k == "derivedFrom"),
        _ => None,
    }) else {
        return changes;
    };
    for (n, parent) in parents.iter_mut().enumerate() {
        let Value::Object(fields) = parent else {
            continue;
        };
        let Some((_, Value::String(value))) = fields.iter_mut().find(|(k, _)| k == "checksum")
        else {
            continue;
        };
        let pointer = format!("/derivedFrom/{n}/checksum");
        if let Some(entry) = ledger.lookup(value) {
            if entry.new != *value {
                let new = entry.new.clone();
                let from = std::mem::replace(value, new.clone());
                changes.push(Change::value_change(
                    ChangeKind::ParentChecksum,
                    &pointer,
                    Some(Value::String(from)),
                    Some(Value::String(new)),
                ));
            }
            continue;
        }
        if ledger.is_new(value) || !migratable {
            continue;
        }
        if crate::checksum::is_canonical_base64_digest(value.as_bytes()) {
            warnings.push(
                Diagnostic::new(
                    Code::MigrateParentUnmapped,
                    "no ledger entry covers this parent checksum: the parent may have been migrated; \
                     migrate it first and pass --ledger",
                )
                .at_pointer(pointer),
            );
            continue;
        }
        // A4': a non-canonical value matched through its canonical encoding.
        let Some(canonical) = recode_checksum(value) else {
            continue;
        };
        if let Some(entry) = ledger.lookup(&canonical) {
            let new = entry.new.clone();
            let from = std::mem::replace(value, new.clone());
            changes.push(Change::value_change(
                ChangeKind::ParentChecksumRecoded,
                &pointer,
                Some(Value::String(from.clone())),
                Some(Value::String(new.clone())),
            ));
            warnings.push(
                Diagnostic::new(
                    Code::MigrateParentChecksumRecoded,
                    format!(
                        "the non-canonical parent checksum {from} matched the ledger through its canonical \
                         encoding {canonical} (the same digest); written as {new}"
                    ),
                )
                .at_pointer(pointer),
            );
        }
    }
    changes
}

/// M3.1 step 7: the working record against the engine's record limits
/// (`yaml_nodes`, `yaml_depth`, `scalar_bytes`), counted as the reader of
/// its container counts them: in a YAML-family container (`count_keys`)
/// every mapping key is a node too.
fn record_limit(engine: &Engine, record: &Value, count_keys: bool) -> Option<Diagnostic> {
    let limits = engine.yaml_limits();
    limits::tally(record, 0, count_keys, &limits)
        .err()
        .map(|over| limits::diagnostic(over, &limits, None))
}

#[cfg(test)]
mod file_tests;
#[cfg(test)]
mod tests;
