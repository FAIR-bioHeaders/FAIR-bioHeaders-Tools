// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! FAIR-bioHeaders read/validate/verify engine (Project 14, Phase 1).
//!
//! One implementation of header framing, exact SHA-512/256 coverage, portable
//! YAML/JSON metadata with exact numbers, strict gzip/BGZF, record-aware
//! schema selection (V1–V7) over digest-pinned bundles, draft 2020-12
//! validation and family predicates, for FASTA, GFA, FHP-FASTA and FHGFF3
//! files and YAML/JSON metadata files. JSON-LD, microdata and FHGM model checks are
//! outside this engine and reported as not run; `derivedFrom` parent-link identity
//! (rule C3) is provided by [`Engine::verify_parent_links`] as a separate,
//! additive result (the read `Report` model and ABI are unchanged).
//! The W2 writers add byte-exact metadata serializers ([`serialize`]) and
//! combine with checksum stamping and restamping ([`Engine::combine_bytes`],
//! [`Engine::combine_path`]), also engine-only.
//! The export lane (Tools #244) composes the microdata reader with those
//! writers: [`Engine::microdata_export`] returns metadata-only YAML/JSON
//! documents and [`Engine::microdata_embed`] emits a file-bound FH* artifact
//! only over supplied sequence bytes ([`export`]); no new emitter, and no
//! checksum is ever invented.
//! W6 adds GA4GH sequence collection digests of a FASTA
//! ([`Engine::seqcol_reader`], [`seqcol`]), engine-only.
//!
//! The engine does no network access, reads no environment variables and
//! starts no threads.
#![forbid(unsafe_code)]

#[doc(hidden)]
pub mod binding;
pub mod checksum;
pub mod combine;
pub mod convert;
pub mod diagnostics;
mod engine;
pub mod export;
pub mod family;
pub mod fhgm;
pub mod framing;
mod fsafe;
pub mod gzip;
pub mod header_report;
mod html_entities;
pub mod json;
pub mod jsonld;
pub mod microdata;
/// `migrate`: FHR 2.x, FHP 1.x and FHGFF3 1.x to Specification v1.0.0
/// (specs/020 `contracts/migrate.md`); the entry points are
/// [`Engine::migrate_bytes`], [`Engine::migrate_path`] and
/// [`Engine::migrate_stream`].
pub mod migrate;
pub mod parentlink;
mod pyrepr_table;
mod radix;
pub mod report;
pub mod schema;
pub mod selection;
pub mod seqcol;
pub mod serialize;
pub mod strip;
/// Unstable: the contracts' non-blank class, public for tests and for
/// specs/020 P9 (migrate), its first planned user; not yet part of the API.
#[doc(hidden)]
pub mod text;
pub mod value;
pub mod vitalstats;
pub mod yaml;
mod yaml_flow;
#[doc(hidden)]
pub mod yaml_queue;

pub use combine::{CombineError, CombinePhase, CombineStream, CombineSummary, Combined};
pub use convert::{ConvertStream, Converted};
pub use engine::{
    ABI_VERSION, CancelHandle, Capabilities, Container, DEFAULT_PROFILE, Engine, EngineBuilder,
    EngineError, InputSource, LimitKind, Operation, Progress, VERIFY_ROOM, Verifier, VerifyError,
};
pub use export::{Embedded, ExportError, ExportFormat, ExportProvenance, Exported, Loss, Warning};
pub use fhgm::{
    ChecksumVerdict as FhgmChecksumVerdict, FhgmContract, FhgmError, FhgmOptions, FhgmReport,
    FhgmTryError, Verdict as FhgmVerdict, fhgm_bundle_json,
};
#[doc(hidden)]
pub use header_report::HeaderReportTryError;
pub use header_report::{
    Check, GenomeInput, GenomeMatch, GenomeReferenceResult, GenomeSource, HeaderReport,
    HeaderReportError, ReferenceParent,
};
pub use jsonld::ContextDiagnostic;
pub use microdata::{
    Contract, Error as MicrodataError, ErrorKind as MicrodataErrorKind, Family as MicrodataFamily,
    Limits as MicrodataLimits, Record as MicrodataRecord, SelfClosing, document_families,
    read_article_record, read_article_record_in, write_scope,
};
pub use parentlink::{
    ANNOTATION_NOTICE, Claim, ClaimVerdict, IDENTITY_NOTICE, NotCheckedReason, ParentDisposition,
    ParentInput, ParentLinkError, ParentLinkOptions, ParentLinkReport, ParentLinkStatus, ParentRow,
    ParentSource, escape_label,
};
pub use report::{
    ChecksumResult, Diagnostic, Layer, LayerResult, LayerStatus, Location, NotRunReason, Outcome,
    Provenance, Report, Selection, Severity,
};
pub use seqcol::{SeqCol, SeqColDigester, SeqColError, SeqColLevel1};
pub use strip::{StripBytesError, StripError, StripSummary, Stripper};
pub use value::{Number, NumberKind, Value};
pub use vitalstats::{FastaStats, VitalStats, VitalStatsError, VitalStatsStream};

/// Named shared operations (Tools#213).
pub mod ops {
    pub use crate::checksum::{is_canonical_base64_digest, sha512_256_base64};
    pub use crate::schema::{C1, check_fht_completeness};
}

/// The engine's reserve-and-release rooms and fallible growths, marked for
/// the Wasm room oracle (specs/021 research R-01). Test-only: without the
/// `room-oracle` feature the marks are empty inline functions.
#[doc(hidden)]
pub mod room_mark;
