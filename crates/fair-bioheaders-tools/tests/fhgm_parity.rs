// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! FHGM model-check parity (Tools#214, W6 slice C; inventory row 18):
//! Tools-Python `bioheaders.fhgm.check_models(data, predecessors)` with
//! `BIOHEADERS_EXPERIMENTAL_FHGM` and `BIOHEADERS_FHGM_CONTRACT` set per
//! entry, captured as DATA in `corpus/fhgm-parity.json` by
//! `specs/014-w6-fhgm-k-rules/parity/generate_fhgm_parity.py`. Every input
//! is embedded (gzip, base64), so this lane needs no checkout.
//!
//! Every rule is ported (B1, K1–K6 and predecessor history). Every entry
//! must match exactly: every layer, the rule, the reason text, the base, the
//! record count, the rule evidence, the pointers, the history count and the
//! per-snapshot evidence (and the report text where recorded), or raise what
//! the reference raises. PyYAML messages that are the engine reader's own
//! and the named divergences are pinned.

use data_encoding::BASE64;
use fair_bioheaders_tools::fhgm::gate_value_enabled;
use fair_bioheaders_tools::{Engine, FhgmContract, FhgmError, FhgmOptions, FhgmReport};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

/// The manifest's entry count; a regenerated manifest must update it.
const EXPECTED_ENTRIES: usize = 1921;
/// The reference commit the manifest was generated from.
const REFERENCE_COMMIT: &str = "3380f95a3c5cb8b71d2f704c6833b7cd1fe333fb";
/// The FHGM suite revision (the reference's `drafts.FHGM.suite.revision`).
const SUITE_COMMIT: &str = "d9d131a02b042023f4784d842a874232fc891069";
/// Entries equal to the reference in every field.
const EXPECTED_EXACT: usize = 1715;
/// PyYAML messages that are the engine reader's own text (a B1 refusal of
/// the carrier, or a predecessor's raised PyYAML error), by mutation (each
/// under both selections).
const EXPECTED_INEXACT_YAML: &[&str] = &[
    "mutation/frame-anchor",
    "mutation/frame-bad-yaml",
    "mutation/frame-duplicate-key",
    "mutation/frame-tab-yaml",
    "mutation/frame-two-checksum-lines",
    "mutation/k6-history-bad-yaml",
    "mutation/k6-history-second-bad",
    // Review of #280: flow forms PyYAML refuses, and duplicate keys equal
    // as Python dict keys.
    "mutation/yaml-flow-long-key",
    "mutation/yaml-flow-literal",
    "mutation/yaml-flow-folded-value",
    "mutation/yaml-flow-question",
    "mutation/yaml-flow-empty-key",
    "mutation/yaml-flow-empty-key-sequence",
    "mutation/yaml-block-empty-key-entry",
    "mutation/yaml-block-empty-key-entry-bare",
    "mutation/yaml-block-empty-key-nested-entry",
    "mutation/yaml-block-empty-key-explicit-value",
    "mutation/yaml-block-empty-key-indentless",
    "mutation/yaml-flow-multiline-key",
    "mutation/yaml-flow-error-before-tag",
    "mutation/yaml-duplicate-float-keys",
    "mutation/yaml-duplicate-nan-keys",
    "mutation/yaml-duplicate-rounded-keys",
];

/// How a pinned entry differs from the reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Divergence {
    /// Decision 9 (specification#296): `pattern` is ECMA-262, whose `\s`
    /// has U+FEFF and not U+001C–U+001F or U+0085; Python's has the reverse. The
    /// record is rejected under K2 either way, by `^\S` in one and by the
    /// `not` pattern in the other, so only the K2 message differs.
    EcmaWhitespace,
    /// A header with a non-string top-level key: PyYAML reads it and the reference
    /// then fails outside its report (`TypeError` in a pattern match); the
    /// engine's reader refuses it, as every released command does, under B1.
    NonStringKey,
    /// Decision 9 again, in an accession's `^\\S+$` (the base schema's
    /// `genomeReference`, checked at B1, and the record's, at K2), where it
    /// changes the verdict: U+0085 and U+001C–U+001F are white space to
    /// Python and not to ECMA-262, so the reference rejects and the engine
    /// passes that rule; U+FEFF is the reverse. With K6 ported, an accession
    /// both header and record carry is a model `pass` here where the
    /// reference rejects at B1; the check pins that exactly.
    EcmaWhitespaceAccession,
    /// A non-string key below the top level: PyYAML reads it, and the
    /// reference judges the value (an `x-` value passes; inside a record it is
    /// a K2 `additionalProperties` reject). The engine's reader (W0) refuses a
    /// non-string key at any depth, under B1. Raised on #214 for a decision.
    NestedNonStringKey,
    /// A plain scalar with U+FEFF in a header value: PyYAML reads it; the
    /// engine's reader refuses it (B1), per the U+FEFF ruling on #214
    /// (comment 7358197481: YAML 1.2 behaviour, quoted forms allowed, never
    /// stripped). Quoted forms match the reference.
    ByteOrderMarkValue,
    /// A flow collection PyYAML reads as other values than YAML 1.2 does
    /// (`[?x]` is `[{x: null}]` to PyYAML, `["?x"]` to YAML 1.2): the
    /// engine's reader refuses it under B1 rather than read it differently.
    FlowValue,
    /// A lone surrogate escape (`"t\\ud800"`) in a record's `featureId`:
    /// PyYAML decodes it and the reference rejects under K4 ("not encodable
    /// as UTF-8"); the engine's W0 reader refuses the escape while reading
    /// the header, under B1 (the W0 reader item on #214, 7367918776).
    LoneSurrogate,
    /// K3 follows current Unicode data (`unicode-normalization`, Unicode
    /// 18.0; Adam's decision on #275), while the reference's `unicodedata`
    /// is its interpreter's (15.1.0 for this manifest). For a code point
    /// whose decomposition or canonical combining class is newer than that,
    /// the two spellings are one model ID here (a K3 reject) and two in the
    /// reference (a model `pass`). The pin names both spellings, and the
    /// engine must give exactly that K3 rejection with K1–K2 passed.
    NewerUnicode(&'static str, &'static str),
    /// Decision 9 through a predecessor whose header and record carry an
    /// accession with U+0085, U+001C or U+001F: the reference rejects that
    /// snapshot at B1 (model `not-run` under B1); the engine accepts it, so
    /// the pointer is judged. Linked to the carrier by an FHR annotates
    /// checksum (`pass`), the pointer resolves and the model passes; beside a
    /// carrier with a normal accession, K6 finds no matching assembly link.
    EcmaWhitespacePredecessor { pass: bool },
    /// Decision 9 the other way through a predecessor: a U+FEFF accession,
    /// which the reference accepts (a model `pass`, or a K6 rejection
    /// beside a normal carrier) and the engine rejects at B1, leaving the
    /// model `not-run` under B1 with no history.
    ByteOrderMarkAccessionPredecessor,
    /// A W0 reader item in a predecessor (#214 7367918776 and 7358197481):
    /// PyYAML reads it and the reference passes; the engine's reader raises
    /// a YAML error, with this text, while reading the predecessor.
    PredecessorReader(&'static str),
    /// [`Divergence::NewerUnicode`] in a predecessor: its two models are one
    /// ID under current Unicode data, so the engine leaves the model
    /// `not-run` under K3 (the snapshot's evidence) where the reference
    /// passes.
    NewerUnicodePredecessor(&'static str, &'static str),
    /// Decision 9 for `.` (review of #279): ECMA-262's `.` excludes U+000D,
    /// U+2028 and U+2029, while Python's excludes only U+000A. The FHGFF3
    /// `identifier` pattern `^[A-Za-z0-9._-]+:.+$` over `ncbi:a<char>b`
    /// rejects here and passes in the reference. In the carrier, that is a B1
    /// rejection of the header and the model. In a predecessor, the model is
    /// `not-run` under B1, where the reference resolves the pointer and
    /// passes.
    EcmaLineTerminator { predecessor: bool },
    /// A raise after a divergence was touched (review of #279): a U+0085
    /// accession in the carrier or an earlier predecessor, then an unreadable
    /// predecessor. The reference stops at B1 over the accession and reports;
    /// the engine accepts the accession and raises reading the predecessor.
    /// The raise carries the `ecma-whitespace` mark.
    MarkedRaise,
    /// A number the reference reads as Python `int` and `float` (review of
    /// Tools-Python #30): a decimal whose binary64 value is another number
    /// (`0.99999999999999999999` is `1.0`, an integer; `1.0e-400` is `0.0`;
    /// `1.0e+400` is `inf`), a `.inf` or `.nan` (printed `None` here, `inf`
    /// or `nan` there), or a decimal integer over Python's 4,300-digit limit
    /// (the reference cannot read the header). The engine keeps the exact
    /// value; the run carries the `python-number` mark.
    PythonNumber,
}

/// Entries where the engine differs, by id.
const DIVERGENCES: &[(&str, Divergence)] = &[
    (
        "mutation/k6-prior-accession-nel-annotates@0.1",
        Divergence::EcmaWhitespacePredecessor { pass: true },
    ),
    (
        "mutation/k6-prior-accession-nel-normal-carrier@0.1",
        Divergence::EcmaWhitespacePredecessor { pass: false },
    ),
    (
        "mutation/k6-prior-accession-nel-annotates@draft",
        Divergence::EcmaWhitespacePredecessor { pass: true },
    ),
    (
        "mutation/k6-prior-accession-nel-normal-carrier@draft",
        Divergence::EcmaWhitespacePredecessor { pass: false },
    ),
    (
        "mutation/k6-prior-accession-fs-annotates@0.1",
        Divergence::EcmaWhitespacePredecessor { pass: true },
    ),
    (
        "mutation/k6-prior-accession-fs-normal-carrier@0.1",
        Divergence::EcmaWhitespacePredecessor { pass: false },
    ),
    (
        "mutation/k6-prior-accession-fs-annotates@draft",
        Divergence::EcmaWhitespacePredecessor { pass: true },
    ),
    (
        "mutation/k6-prior-accession-fs-normal-carrier@draft",
        Divergence::EcmaWhitespacePredecessor { pass: false },
    ),
    (
        "mutation/k6-prior-accession-us-annotates@0.1",
        Divergence::EcmaWhitespacePredecessor { pass: true },
    ),
    (
        "mutation/k6-prior-accession-us-normal-carrier@0.1",
        Divergence::EcmaWhitespacePredecessor { pass: false },
    ),
    (
        "mutation/k6-prior-accession-us-annotates@draft",
        Divergence::EcmaWhitespacePredecessor { pass: true },
    ),
    (
        "mutation/k6-prior-accession-us-normal-carrier@draft",
        Divergence::EcmaWhitespacePredecessor { pass: false },
    ),
    (
        "mutation/k6-prior-accession-bom-annotates@0.1",
        Divergence::ByteOrderMarkAccessionPredecessor,
    ),
    (
        "mutation/k6-prior-accession-bom-normal-carrier@0.1",
        Divergence::ByteOrderMarkAccessionPredecessor,
    ),
    (
        "mutation/k6-prior-reader-nested-key@0.1",
        Divergence::PredecessorReader("Metadata object keys must be strings"),
    ),
    (
        "mutation/k6-prior-reader-lone-surrogate@0.1",
        Divergence::PredecessorReader(
            "while parsing a quoted scalar, found invalid Unicode character escape code",
        ),
    ),
    (
        "mutation/k6-prior-reader-bom-value@0.1",
        Divergence::PredecessorReader("a byte order mark must not appear inside a document"),
    ),
    (
        "mutation/k6-prior-unicode-1ad0@0.1",
        Divergence::NewerUnicodePredecessor("a\u{1ad0}\u{323}", "\u{1ea1}\u{1ad0}"),
    ),
    (
        "mutation/k6-prior-unicode-105c9@0.1",
        Divergence::NewerUnicodePredecessor("\u{105c9}", "\u{105d2}\u{307}"),
    ),
    (
        "mutation/k6-prior-accession-bom-annotates@draft",
        Divergence::ByteOrderMarkAccessionPredecessor,
    ),
    (
        "mutation/k6-prior-accession-bom-normal-carrier@draft",
        Divergence::ByteOrderMarkAccessionPredecessor,
    ),
    (
        "mutation/k6-prior-reader-nested-key@draft",
        Divergence::PredecessorReader("Metadata object keys must be strings"),
    ),
    (
        "mutation/k6-prior-reader-lone-surrogate@draft",
        Divergence::PredecessorReader(
            "while parsing a quoted scalar, found invalid Unicode character escape code",
        ),
    ),
    (
        "mutation/k6-prior-reader-bom-value@draft",
        Divergence::PredecessorReader("a byte order mark must not appear inside a document"),
    ),
    (
        "mutation/k6-prior-unicode-1ad0@draft",
        Divergence::NewerUnicodePredecessor("a\u{1ad0}\u{323}", "\u{1ea1}\u{1ad0}"),
    ),
    (
        "mutation/k6-prior-unicode-105c9@draft",
        Divergence::NewerUnicodePredecessor("\u{105c9}", "\u{105d2}\u{307}"),
    ),
    (
        "mutation/k3-unicode-after-15-1-105c9@0.1",
        Divergence::NewerUnicode("\u{105c9}", "\u{105d2}\u{307}"),
    ),
    (
        "mutation/k3-unicode-after-15-1-105c9@draft",
        Divergence::NewerUnicode("\u{105c9}", "\u{105d2}\u{307}"),
    ),
    (
        "mutation/k3-unicode-after-15-1-11383@0.1",
        Divergence::NewerUnicode("\u{11383}", "\u{11382}\u{113c9}"),
    ),
    (
        "mutation/k3-unicode-after-15-1-11383@draft",
        Divergence::NewerUnicode("\u{11383}", "\u{11382}\u{113c9}"),
    ),
    (
        "mutation/k3-unicode-after-15-1-16d68@0.1",
        Divergence::NewerUnicode("\u{16d68}", "\u{16d67}\u{16d67}"),
    ),
    (
        "mutation/k3-unicode-after-15-1-16d68@draft",
        Divergence::NewerUnicode("\u{16d68}", "\u{16d67}\u{16d67}"),
    ),
    (
        "mutation/k3-ccc-reorder@0.1",
        Divergence::NewerUnicode("a\u{1ad0}\u{323}", "\u{1ea1}\u{1ad0}"),
    ),
    (
        "mutation/k3-ccc-reorder@draft",
        Divergence::NewerUnicode("a\u{1ad0}\u{323}", "\u{1ea1}\u{1ad0}"),
    ),
    (
        "mutation/k3-ccc-reorder-0897@0.1",
        Divergence::NewerUnicode("a\u{897}\u{323}", "\u{1ea1}\u{897}"),
    ),
    (
        "mutation/k3-ccc-reorder-0897@draft",
        Divergence::NewerUnicode("a\u{897}\u{323}", "\u{1ea1}\u{897}"),
    ),
    (
        "mutation/k3-ccc-reorder-10ecb@0.1",
        Divergence::NewerUnicode("a\u{10ecb}\u{323}", "\u{1ea1}\u{10ecb}"),
    ),
    (
        "mutation/k3-ccc-reorder-10ecb@draft",
        Divergence::NewerUnicode("a\u{10ecb}\u{323}", "\u{1ea1}\u{10ecb}"),
    ),
    ("mutation/k4-lone-surrogate@0.1", Divergence::LoneSurrogate),
    (
        "mutation/k4-lone-surrogate@draft",
        Divergence::LoneSurrogate,
    ),
    (
        "mutation/b1-accession-nel-header@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-nel-header@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-nel-both@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-nel-both@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-nel-record@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-nel-record@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-fs-header@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-fs-header@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-fs-both@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-fs-both@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-fs-record@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-fs-record@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-us-header@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-us-header@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-us-both@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-us-both@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-us-record@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-us-record@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-bom-header@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-bom-header@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-bom-both@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/b1-accession-bom-both@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-bom-record@0.1",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/k2-accession-bom-record@draft",
        Divergence::EcmaWhitespaceAccession,
    ),
    (
        "mutation/frame-nested-key-extension@0.1",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-extension@draft",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-extension-deep@0.1",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-extension-deep@draft",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-record@0.1",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-record@draft",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-record-genome@0.1",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-record-genome@draft",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-taxon@0.1",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-nested-key-taxon@draft",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/frame-bom-value-plain@0.1",
        Divergence::ByteOrderMarkValue,
    ),
    (
        "mutation/frame-bom-value-plain@draft",
        Divergence::ByteOrderMarkValue,
    ),
    (
        "mutation/frame-bom-value-plain-alone@0.1",
        Divergence::ByteOrderMarkValue,
    ),
    (
        "mutation/frame-bom-value-plain-alone@draft",
        Divergence::ByteOrderMarkValue,
    ),
    ("mutation/frame-int-key@0.1", Divergence::NonStringKey),
    ("mutation/frame-int-key@draft", Divergence::NonStringKey),
    // Review of #280: a nested non-string key before a top-level one is
    // still the top-level divergence (the reference checks the root first).
    (
        "mutation/yaml-nested-key-then-root-key@0.1",
        Divergence::NonStringKey,
    ),
    (
        "mutation/yaml-nested-key-then-root-key@draft",
        Divergence::NonStringKey,
    ),
    (
        "mutation/yaml-distinct-int-float-keys@0.1",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/yaml-distinct-int-float-keys@draft",
        Divergence::NestedNonStringKey,
    ),
    (
        "mutation/yaml-flow-question-adjacent@0.1",
        Divergence::FlowValue,
    ),
    (
        "mutation/yaml-flow-question-adjacent@draft",
        Divergence::FlowValue,
    ),
    ("mutation/k2-featureId-bom@0.1", Divergence::EcmaWhitespace),
    (
        "mutation/k2-featureId-bom@draft",
        Divergence::EcmaWhitespace,
    ),
    ("mutation/k2-featureId-fs@0.1", Divergence::EcmaWhitespace),
    ("mutation/k2-featureId-fs@draft", Divergence::EcmaWhitespace),
    ("mutation/k2-modelId-bom@0.1", Divergence::EcmaWhitespace),
    ("mutation/k2-modelId-bom@draft", Divergence::EcmaWhitespace),
    ("mutation/k2-modelId-fs@0.1", Divergence::EcmaWhitespace),
    ("mutation/k2-modelId-fs@draft", Divergence::EcmaWhitespace),
    (
        "mutation/k2-modelVersion-bom@0.1",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/k2-modelVersion-bom@draft",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/k2-modelVersion-fs@0.1",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/k2-modelVersion-fs@draft",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/k2-reuseConditions-bom@0.1",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/k2-reuseConditions-bom@draft",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/k2-reuseConditions-fs@0.1",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/k2-reuseConditions-fs@draft",
        Divergence::EcmaWhitespace,
    ),
    (
        "mutation/identifier-dot-cr@0.1",
        Divergence::EcmaLineTerminator { predecessor: false },
    ),
    (
        "mutation/identifier-dot-cr@draft",
        Divergence::EcmaLineTerminator { predecessor: false },
    ),
    (
        "mutation/identifier-dot-ls@0.1",
        Divergence::EcmaLineTerminator { predecessor: false },
    ),
    (
        "mutation/identifier-dot-ls@draft",
        Divergence::EcmaLineTerminator { predecessor: false },
    ),
    (
        "mutation/identifier-dot-ps@0.1",
        Divergence::EcmaLineTerminator { predecessor: false },
    ),
    (
        "mutation/identifier-dot-ps@draft",
        Divergence::EcmaLineTerminator { predecessor: false },
    ),
    (
        "mutation/k6-prior-identifier-dot-cr@0.1",
        Divergence::EcmaLineTerminator { predecessor: true },
    ),
    (
        "mutation/k6-prior-identifier-dot-cr@draft",
        Divergence::EcmaLineTerminator { predecessor: true },
    ),
    (
        "mutation/k6-prior-identifier-dot-ls@0.1",
        Divergence::EcmaLineTerminator { predecessor: true },
    ),
    (
        "mutation/k6-prior-identifier-dot-ls@draft",
        Divergence::EcmaLineTerminator { predecessor: true },
    ),
    (
        "mutation/k6-prior-identifier-dot-ps@0.1",
        Divergence::EcmaLineTerminator { predecessor: true },
    ),
    (
        "mutation/k6-prior-identifier-dot-ps@draft",
        Divergence::EcmaLineTerminator { predecessor: true },
    ),
    (
        "mutation/k6-prior-nel-then-unreadable@0.1",
        Divergence::MarkedRaise,
    ),
    (
        "mutation/k6-prior-nel-then-unreadable@draft",
        Divergence::MarkedRaise,
    ),
    (
        "mutation/carrier-nel-then-unreadable@0.1",
        Divergence::MarkedRaise,
    ),
    (
        "mutation/carrier-nel-then-unreadable@draft",
        Divergence::MarkedRaise,
    ),
    (
        "mutation/number-int-decimal-4301@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-int-decimal-4301@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-int-decimal-4301-total@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-int-decimal-4301-total@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-int-negative-decimal-4301@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-int-negative-decimal-4301@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-int-negative-decimal-4301-total@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-int-negative-decimal-4301-total@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-excess-precision@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-excess-precision@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-excess-precision-up@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-excess-precision-up@draft",
        Divergence::PythonNumber,
    ),
    ("mutation/number-single-inf@0.1", Divergence::PythonNumber),
    ("mutation/number-single-inf@draft", Divergence::PythonNumber),
    ("mutation/number-single-nan@0.1", Divergence::PythonNumber),
    ("mutation/number-single-nan@draft", Divergence::PythonNumber),
    (
        "mutation/number-single-negative-inf@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-negative-inf@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-negative-underflow@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-negative-underflow@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-overflow@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-overflow@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-overflow-max@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-overflow-max@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-subnormal-underflow@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-subnormal-underflow@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-underflow@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-single-underflow@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-excess-precision@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-excess-precision@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-excess-precision-up@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-excess-precision-up@draft",
        Divergence::PythonNumber,
    ),
    ("mutation/number-total-inf@0.1", Divergence::PythonNumber),
    ("mutation/number-total-inf@draft", Divergence::PythonNumber),
    ("mutation/number-total-nan@0.1", Divergence::PythonNumber),
    ("mutation/number-total-nan@draft", Divergence::PythonNumber),
    (
        "mutation/number-total-negative-inf@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-negative-inf@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-overflow@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-overflow@draft",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-overflow-max@0.1",
        Divergence::PythonNumber,
    ),
    (
        "mutation/number-total-overflow-max@draft",
        Divergence::PythonNumber,
    ),
];

fn manifest() -> Json {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/fhgm-parity.json"),
        )
        .expect("committed FHGM parity manifest"),
    )
    .unwrap()
}

/// The top-level keys where two reports differ, for failure messages.
fn diff_keys(got: &Json, want: &Json) -> String {
    let mut keys: Vec<&String> = want.as_object().unwrap().keys().collect();
    keys.extend(got.as_object().unwrap().keys());
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .filter(|k| got.get(k.as_str()) != want.get(k.as_str()))
        .map(|k| {
            format!(
                "\n  {k}: engine {:?} wanted {:?}",
                got.get(k.as_str()),
                want.get(k.as_str())
            )
        })
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn blob(manifest: &Json, digest: &str) -> Vec<u8> {
    let packed = BASE64
        .decode(manifest["blobs"][digest].as_str().expect("blob").as_bytes())
        .unwrap();
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&packed[..])
        .read_to_end(&mut out)
        .unwrap();
    assert_eq!(sha256_hex(&out), digest, "blob digest");
    out
}

/// The reference layers with the selection's constant fields restored and
/// the rule evidence expanded.
fn expand(manifest: &Json, entry: &Json) -> Json {
    let selection = &manifest["selections"][entry["selection"].as_str().unwrap()];
    let mut layers = entry["layers"].clone();
    for key in ["contract", "disclosure", "feature_reason"] {
        layers[key] = selection[key].clone();
    }
    layers["rules"] = expand_rules(&layers["rules"]);
    if let Some(snapshots) = layers["snapshots"].as_array_mut() {
        for snapshot in snapshots {
            snapshot["rules"] = expand_rules(&snapshot["rules"]);
        }
    }
    layers
}

fn expand_rules(rules: &Json) -> Json {
    let standard = |rule: &str| match rule {
        "K1" => "transport evaluated",
        "K2" => "all record shapes evaluated",
        "K3" => "all model identities evaluated",
        "K4" => "complete inventory evaluated",
        "K5" => "all references compared",
        _ => "selected-file revision claims evaluated",
    };
    let mut out = serde_json::Map::new();
    for n in 1..=6 {
        let rule = format!("K{n}");
        let value = match rules.get(&rule) {
            None => json!({"status": "not-run", "reason": "prerequisite not met"}),
            Some(Json::String(s)) if s == "pass" => {
                json!({"status": "pass", "reason": standard(&rule)})
            }
            Some(other) => other.clone(),
        };
        out.insert(rule, value);
    }
    Json::Object(out)
}

/// The engine report as the reference's `layers()`.
fn layers_of(report: &FhgmReport) -> Json {
    let rules: serde_json::Map<String, Json> = report
        .rules
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                json!({"status": v.status.as_str(), "reason": v.reason}),
            )
        })
        .collect();
    json!({
        "model": report.model.as_str(),
        "contract": report.contract,
        "header": report.header.as_str(),
        "checksum": report.checksum.as_str(),
        "feature": report.feature.as_str(),
        "rule": report.rule,
        "reason": report.reason,
        "base": report.base,
        "base_sha256": report.base_sha256,
        "records": report.records,
        "pointers": report.pointers.iter().map(|p| json!({
            "modelId": p.model_id, "verdict": p.verdict, "detail": p.detail
        })).collect::<Vec<_>>(),
        "history": report.history,
        "feature_reason": report.feature_reason,
        "disclosure": report.disclosure,
        "rules": rules,
        "snapshots": report.snapshots.iter().map(|s| json!({
            "subject": s.subject,
            "rules": s.rules.iter().map(|(k, v)| (k.clone(), json!({"status": v.status.as_str(), "reason": v.reason}))).collect::<serde_json::Map<_, _>>()
        })).collect::<Vec<_>>(),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Equal to the reference.
    Exact,
    /// Equal but for a PyYAML message that is the engine reader's own.
    InexactYaml,
}

fn run(engine: &Engine, manifest: &Json, entry: &Json) -> Result<FhgmReport, FhgmError> {
    let data = blob(manifest, entry["input"].as_str().unwrap());
    let prior: Vec<Vec<u8>> = entry["predecessors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| blob(manifest, d.as_str().unwrap()))
        .collect();
    let prior: Vec<&[u8]> = prior.iter().map(Vec::as_slice).collect();
    FhgmContract::from_selection(entry["contract"].as_str()).and_then(|contract| {
        engine.fhgm_check_models(
            &data,
            &prior,
            FhgmOptions {
                enabled: gate_value_enabled(entry["enabled"].as_str()),
                contract,
            },
        )
    })
}

/// Whether a pinned entry still differs in exactly the pinned way.
fn check_divergence(
    engine: &Engine,
    manifest: &Json,
    entry: &Json,
    kind: Divergence,
) -> Result<(), String> {
    let id = entry["id"].as_str().unwrap();
    if let Divergence::PredecessorReader(message) = kind {
        // The engine raises where the reference reports a pass.
        let raised = run(engine, manifest, entry);
        return if entry["layers"]["model"] == "pass"
            && matches!(&raised, Err(FhgmError::Raised { python_type, message: m, message_exact: false, .. })
                if python_type == "YAMLError" && m == message)
        {
            Ok(())
        } else {
            Err(format!(
                "{id}: not the pinned predecessor reader divergence: {raised:?}"
            ))
        };
    }
    if kind == Divergence::PythonNumber {
        let result = run(engine, manifest, entry);
        let marks: &[&str] = match &result {
            Ok(report) => &report.divergences,
            Err(FhgmError::Raised { divergences, .. }) => divergences,
            Err(_) => &[],
        };
        return if marks.contains(&"python-number") {
            Ok(())
        } else {
            Err(format!(
                "{id}: not the pinned number divergence: {result:?}"
            ))
        };
    }
    if kind == Divergence::MarkedRaise {
        let raised = run(engine, manifest, entry);
        let expected = expand(manifest, entry);
        return if entry.get("raises").is_none()
            && expected["rule"] == "B1"
            && matches!(&raised, Err(FhgmError::Raised { divergences, message_exact: false, .. })
                if divergences.contains(&"ecma-whitespace"))
        {
            Ok(())
        } else {
            Err(format!("{id}: not the pinned marked raise: {raised:?}"))
        };
    }
    let report = run(engine, manifest, entry).map_err(|e| format!("{id}: engine error {e:?}"))?;
    let got = layers_of(&report);
    match kind {
        Divergence::EcmaLineTerminator { predecessor } => {
            let expected = expand(manifest, entry);
            let by_dot = got["reason"].as_str().is_some_and(|r| {
                r.contains("$.identifier[0]: ")
                    && r.contains("does not match '^[A-Za-z0-9._-]+:.+$'")
            });
            let (model, header) = if predecessor {
                ("not-run", "pass")
            } else {
                ("reject", "reject")
            };
            if expected["model"] == "pass"
                && got["model"] == model
                && got["header"] == header
                && got["rule"] == "B1"
                && by_dot
                && report.divergences.contains(&"ecma-line-terminator")
            {
                Ok(())
            } else {
                Err(format!(
                    "{id}: not the pinned line-terminator divergence: {got}"
                ))
            }
        }
        Divergence::MarkedRaise | Divergence::PythonNumber => unreachable!("handled above"),
        Divergence::EcmaWhitespace => {
            let expected = expand(manifest, entry);
            let mut same = got.clone();
            same["reason"] = expected["reason"].clone();
            same["rules"]["K2"]["reason"] = expected["rules"]["K2"]["reason"].clone();
            let pattern = |r: &Json| {
                r.as_str().is_some_and(|r| {
                    r.contains("does not match '^\\\\S'")
                        || r.contains("should not be valid under {'pattern': '\\\\s$|")
                })
            };
            if same == expected
                && expected["rule"] == "K2"
                && pattern(&got["reason"])
                && got["reason"] != expected["reason"]
            {
                Ok(())
            } else {
                Err(format!("{id}: not the pinned pattern divergence: {got}"))
            }
        }
        Divergence::NonStringKey => {
            let reason =
                "the FHGFF3 header cannot be read: FHR metadata must be an object with string keys";
            if entry["raises"]["type"] == "TypeError"
                && got["model"] == "reject"
                && got["rule"] == "B1"
                && got["reason"] == reason
            {
                Ok(())
            } else {
                Err(format!(
                    "{id}: not the pinned non-string-key divergence: {got}"
                ))
            }
        }
        Divergence::EcmaWhitespaceAccession => {
            let expected = expand(manifest, entry);
            let by_accession = |r: &Json| {
                r.as_str().is_some_and(|r| {
                    r.contains("genomeReference.accession: ")
                        && r.contains("does not match '^\\\\S+$'")
                })
            };
            // Where ECMA-262 reads the accession as non-space, the engine's
            // verdict is fixed too: a K5 contradiction when only one side
            // carries it, and a model pass (every rule passed, no history)
            // when header and record agree on it.
            let all_pass = (1..=6).all(|n| got["rules"][format!("K{n}")]["status"] == "pass");
            let engine_ok = if by_accession(&got["reason"]) {
                // U+FEFF: the engine's whole outcome is a pattern reject,
                // at B1 when the header carries it, else at K2.
                let at_b1 = !id.contains("-record@");
                let reason = if at_b1 {
                    format!(
                        "the carrier does not satisfy the released FHGFF3 base it cites (v0.6.0): \
                         $.genomeReference.accession: {} does not match '^\\\\S+$'",
                        fair_bioheaders_tools::yaml::py_repr("GCF\u{feff}1")
                    )
                } else {
                    format!(
                        "model record 0 is invalid under draft contract v0.1: \
                         $.reference.genomeReference.accession: {} does not match '^\\\\S+$'",
                        fair_bioheaders_tools::yaml::py_repr("GCF\u{feff}1")
                    )
                };
                let mut want = expected.clone();
                want["model"] = "reject".into();
                want["rule"] = if at_b1 { "B1" } else { "K2" }.into();
                want["reason"] = reason.clone().into();
                want["header"] = if at_b1 { "reject" } else { "pass" }.into();
                for n in 1..=6 {
                    want["rules"][format!("K{n}")] =
                        json!({"status": "not-run", "reason": "prerequisite not met"});
                }
                if !at_b1 {
                    want["rules"]["K1"] =
                        json!({"status": "pass", "reason": "transport evaluated"});
                    want["rules"]["K2"] = json!({"status": "reject", "reason": reason});
                }
                want["pointers"] = json!([]);
                want["history"] = 0.into();
                id.contains("-bom-") && !by_accession(&expected["reason"]) && got == want
            } else if id.contains("-both@") {
                by_accession(&expected["reason"])
                    && got["model"] == "pass"
                    && got["header"] == "pass"
                    && got["checksum"] == "verify"
                    && all_pass
                    && got["pointers"] == json!([])
                    && got["history"] == 0
            } else {
                by_accession(&expected["reason"])
                    && got["model"] == "reject"
                    && got["rule"] == "K5"
                    && got["reason"].as_str().is_some_and(|r| {
                        r.ends_with("carries a reference that contradicts the file genome link")
                    })
            };
            if engine_ok {
                Ok(())
            } else {
                Err(format!("{id}: not the pinned accession divergence: {got}"))
            }
        }
        Divergence::NestedNonStringKey => {
            let reason = "the FHGFF3 header cannot be read: Metadata object keys must be strings";
            if entry.get("raises").is_none()
                && got["model"] == "reject"
                && got["rule"] == "B1"
                && got["reason"] == reason
            {
                Ok(())
            } else {
                Err(format!("{id}: not the pinned nested-key divergence: {got}"))
            }
        }
        Divergence::FlowValue => {
            let reason = got["reason"].as_str().unwrap_or_default();
            if entry.get("raises").is_none()
                && got["rule"] == "B1"
                && reason.starts_with(
                    "the FHGFF3 header cannot be read: PyYAML reads this flow collection",
                )
            {
                Ok(())
            } else {
                Err(format!("{id}: not the pinned flow-value divergence: {got}"))
            }
        }
        Divergence::ByteOrderMarkValue => {
            let reason = got["reason"].as_str().unwrap_or_default();
            if entry["layers"]["model"] == "pass"
                && got["rule"] == "B1"
                && reason.starts_with("the FHGFF3 header cannot be read: ")
                && reason.contains("byte order mark")
            {
                Ok(())
            } else {
                Err(format!(
                    "{id}: not the pinned byte-order-mark divergence: {got}"
                ))
            }
        }
        Divergence::NewerUnicode(first, second) => {
            let expected = expand(manifest, entry);
            let spelling = std::cmp::min(first, second);
            let reason = format!(
                "Ambiguous model ID {}: 2 records share it in one snapshot (2 spellings equal under NFC normalisation)",
                fair_bioheaders_tools::yaml::py_repr(spelling)
            );
            let mut want = expected.clone();
            want["model"] = "reject".into();
            want["rule"] = "K3".into();
            want["reason"] = reason.clone().into();
            want["rules"]["K3"] = json!({"status": "reject", "reason": reason});
            for n in 4..=6 {
                want["rules"][format!("K{n}")] =
                    json!({"status": "not-run", "reason": "prerequisite not met"});
            }
            want["pointers"] = json!([]);
            want["history"] = 0.into();
            want["snapshots"] = json!([]);
            if expected["model"] == "pass" && got == want {
                Ok(())
            } else {
                Err(format!(
                    "{id}: not the pinned Unicode divergence:{}",
                    diff_keys(&got, &want)
                ))
            }
        }
        Divergence::EcmaWhitespacePredecessor { pass } => {
            let expected = expand(manifest, entry);
            let reference_ok = expected["model"] == "not-run"
                && expected["rule"] == "B1"
                && expected["reason"].as_str().is_some_and(|r| {
                    r.contains("$.genomeReference.accession: ")
                        && r.contains("does not match '^\\\\S+$'")
                });
            let mut want = expected.clone();
            let carrier_pass = (1..=5).all(|n| got["rules"][format!("K{n}")]["status"] == "pass");
            let snapshot_pass = got["snapshots"].as_array().is_some_and(|s| {
                s.len() == 1 && (1..=5).all(|n| s[0]["rules"][format!("K{n}")]["status"] == "pass")
            });
            want["history"] = 1.into();
            want["snapshots"] = got["snapshots"].clone();
            if pass {
                want["model"] = "pass".into();
                want["rule"] = Json::Null;
                want["reason"] = Json::Null;
                want["rules"]["K6"] =
                    json!({"status": "pass", "reason": "selected-file revision claims evaluated"});
                let pointer = &got["pointers"][0];
                want["pointers"] = got["pointers"].clone();
                let resolved = got["pointers"].as_array().is_some_and(|p| p.len() == 1)
                    && pointer["modelId"] == "model-a"
                    && pointer["verdict"] == "resolvable"
                    && pointer["detail"]
                        .as_str()
                        .is_some_and(|d| d.ends_with("... version '1'"));
                if reference_ok && carrier_pass && snapshot_pass && resolved && got == want {
                    Ok(())
                } else {
                    Err(format!(
                        "{id}: not the pinned predecessor pass:{}",
                        diff_keys(&got, &want)
                    ))
                }
            } else {
                let detail = "no matching assembly link with the predecessor snapshot";
                let reason = format!("Model 'model-a' predecessor is unresolvable: {detail}");
                want["model"] = "reject".into();
                want["rule"] = "K6".into();
                want["reason"] = reason.clone().into();
                want["rules"]["K6"] = json!({"status": "reject", "reason": reason});
                want["pointers"] =
                    json!([{"modelId": "model-a", "verdict": "unresolvable", "detail": detail}]);
                if reference_ok && carrier_pass && snapshot_pass && got == want {
                    Ok(())
                } else {
                    Err(format!(
                        "{id}: not the pinned predecessor K6 reject:{}",
                        diff_keys(&got, &want)
                    ))
                }
            }
        }
        Divergence::ByteOrderMarkAccessionPredecessor => {
            let expected = expand(manifest, entry);
            let reference_ok = expected["model"] == "pass"
                || (expected["model"] == "reject" && expected["rule"] == "K6");
            let reason = got["reason"].as_str().unwrap_or_default();
            let snapshot_not_run = got["snapshots"].as_array().is_some_and(|s| {
                s.len() == 1
                    && (1..=6).all(|n| {
                        s[0]["rules"][format!("K{n}")]
                            == json!({"status": "not-run", "reason": "prerequisite not met"})
                    })
            });
            let carrier_pass = (1..=5)
                .all(|n| got["rules"][format!("K{n}")] == expected["rules"][format!("K{n}")]);
            if reference_ok
                && got["model"] == "not-run"
                && got["rule"] == "B1"
                && reason
                    .starts_with("the carrier does not satisfy the released FHGFF3 base it cites (")
                && reason.ends_with(&format!(
                    "$.genomeReference.accession: {} does not match '^\\\\S+$'",
                    fair_bioheaders_tools::yaml::py_repr(if id.contains("annotates") {
                        "SYN\u{feff}X.1"
                    } else {
                        "GCF\u{feff}1"
                    })
                ))
                && carrier_pass
                && snapshot_not_run
                && got["history"] == 0
                && got["pointers"] == json!([])
                && ["header", "checksum", "base", "base_sha256", "records"]
                    .iter()
                    .all(|k| got[*k] == expected[*k])
            {
                Ok(())
            } else {
                Err(format!(
                    "{id}: not the pinned U+FEFF predecessor divergence: {got}"
                ))
            }
        }
        Divergence::PredecessorReader(_) => unreachable!("handled above"),
        Divergence::NewerUnicodePredecessor(first, second) => {
            let expected = expand(manifest, entry);
            let reason = format!(
                "Ambiguous model ID {}: 2 records share it in one snapshot (2 spellings equal under NFC normalisation)",
                fair_bioheaders_tools::yaml::py_repr(std::cmp::min(first, second))
            );
            let snapshot = &got["snapshots"][0]["rules"];
            let snapshot_ok = got["snapshots"].as_array().is_some_and(|s| s.len() == 1)
                && snapshot["K1"]["status"] == "pass"
                && snapshot["K2"]["status"] == "pass"
                && snapshot["K3"] == json!({"status": "reject", "reason": reason});
            let carrier_pass = (1..=5)
                .all(|n| got["rules"][format!("K{n}")] == expected["rules"][format!("K{n}")]);
            if expected["model"] == "pass"
                && got["model"] == "not-run"
                && got["rule"] == "K3"
                && got["reason"] == reason
                && snapshot_ok
                && carrier_pass
                && got["history"] == 0
                && got["pointers"] == json!([])
            {
                Ok(())
            } else {
                Err(format!(
                    "{id}: not the pinned predecessor Unicode divergence: {got}"
                ))
            }
        }
        Divergence::LoneSurrogate => {
            let expected = expand(manifest, entry);
            let reason = got["reason"].as_str().unwrap_or_default();
            if expected["rule"] == "K4"
                && expected["reason"]
                    .as_str()
                    .is_some_and(|r| r.contains("is not encodable as UTF-8"))
                && got["rule"] == "B1"
                && reason.starts_with("the FHGFF3 header cannot be read: ")
            {
                Ok(())
            } else {
                Err(format!(
                    "{id}: not the pinned lone-surrogate divergence: {got}"
                ))
            }
        }
    }
}

fn check(engine: &Engine, manifest: &Json, entry: &Json) -> Result<Outcome, String> {
    let differs = |what: String| Err(format!("{}: {what}", entry["id"]));
    let got = run(engine, manifest, entry);
    match (got, entry.get("raises")) {
        (Err(error), Some(raises)) => {
            let (python_type, message, exact) = match &error {
                FhgmError::Lane(message) => ("FHGMLaneError", message.as_str(), true),
                FhgmError::Raised {
                    python_type,
                    message,
                    message_exact,
                    ..
                } => (python_type.as_str(), message.as_str(), *message_exact),
                other => return differs(format!("engine error {other:?}")),
            };
            // A PyYAML error: the generator records its full class, which
            // must name the same exception, or `YAMLError` for any of them.
            let yaml_class = raises["yaml_class"].as_str();
            let type_ok = python_type == raises["type"]
                || (python_type == "YAMLError"
                    && yaml_class.is_some_and(|c| c.starts_with("yaml.")));
            if !type_ok || (exact && message != raises["message"]) {
                return differs(format!(
                    "raises {python_type}: {message}\n  reference {raises}"
                ));
            }
            if !exact {
                if yaml_class.is_some() {
                    return Ok(Outcome::InexactYaml);
                }
                return differs(format!("inexact {python_type}: {message}"));
            }
            Ok(Outcome::Exact)
        }
        (Ok(report), None) => {
            let expected = expand(manifest, entry);
            let got = layers_of(&report);
            let selection = &manifest["selections"][entry["selection"].as_str().unwrap()];
            let warnings: Vec<String> = match entry.get("warnings") {
                None => Vec::new(),
                Some(Json::String(s)) if s == "selection" => selection["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|w| w["message"].as_str().unwrap().to_owned())
                    .collect(),
                Some(other) => return differs(format!("unexpected warnings {other}")),
            };
            if report.warnings != warnings {
                return differs(format!("warnings {:?}", report.warnings));
            }
            if report.label != selection["label"] {
                return differs(format!("label {}", report.label));
            }
            {
                // Every rule is ported: the whole report is compared.
                if report.inexact.contains(&"reason") {
                    let prefix = "the FHGFF3 header cannot be read: ";
                    let mut same = got.clone();
                    same["reason"] = expected["reason"].clone();
                    if same != expected
                        || !expected["reason"]
                            .as_str()
                            .is_some_and(|r| r.starts_with(prefix))
                        || !report
                            .reason
                            .as_deref()
                            .is_some_and(|r| r.starts_with(prefix))
                    {
                        return differs(format!(
                            "inexact\n  engine    {got}\n  reference {expected}"
                        ));
                    }
                    return Ok(Outcome::InexactYaml);
                }
                if got != expected {
                    let keys: Vec<String> = expected
                        .as_object()
                        .unwrap()
                        .iter()
                        .filter(|(k, v)| &got[k.as_str()] != *v)
                        .map(|(k, v)| format!("\n  {k}: engine {} reference {v}", got[k.as_str()]))
                        .collect();
                    return differs(keys.concat());
                }
                if let Some(text) = entry.get("text") {
                    if report.text() != text.as_str().unwrap() {
                        return differs(format!(
                            "text\n{}\n  reference\n{}",
                            report.text(),
                            text.as_str().unwrap()
                        ));
                    }
                }
                Ok(Outcome::Exact)
            }
        }
        (got, _) => differs(format!(
            "engine {got:?}\n  reference {}",
            entry.get("raises").unwrap_or(&entry["layers"])
        )),
    }
}

#[test]
fn fhgm_matches_the_reference() {
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    let engine = Engine::new().unwrap();
    let divergences: BTreeMap<&str, Divergence> = DIVERGENCES.iter().copied().collect();
    let mut failures = Vec::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut diverged = Vec::new();
    let mut inexact = std::collections::BTreeSet::new();
    for entry in entries {
        let id = entry["id"].as_str().unwrap();
        match check(&engine, &manifest, entry) {
            Ok(outcome) => {
                if outcome == Outcome::InexactYaml {
                    inexact.insert(id.rsplit_once('@').unwrap().0.to_owned());
                }
                if divergences.contains_key(id) {
                    failures.push(format!("{id}: pinned as a divergence but now matches"));
                }
                *counts.entry(format!("{outcome:?}")).or_default() += 1;
            }
            Err(_) if divergences.contains_key(id) => {
                match check_divergence(&engine, &manifest, entry, divergences[id]) {
                    Ok(()) => diverged.push(id),
                    Err(f) => failures.push(f),
                }
            }
            Err(f) => failures.push(f),
        }
    }
    for f in failures.iter().take(25) {
        eprintln!("{f}\n");
    }
    assert!(
        failures.is_empty(),
        "{} of {} entries differ; outcomes {counts:?}",
        failures.len(),
        entries.len()
    );
    assert_eq!(
        diverged.len(),
        DIVERGENCES.len(),
        "every pinned divergence still diverges"
    );
    assert_eq!(entries.len(), EXPECTED_ENTRIES, "update EXPECTED_ENTRIES");
    assert_eq!(
        counts.get("Exact").copied().unwrap_or(0),
        EXPECTED_EXACT,
        "{counts:?}"
    );
    assert_eq!(
        EXPECTED_EXACT + 2 * EXPECTED_INEXACT_YAML.len() + DIVERGENCES.len(),
        EXPECTED_ENTRIES,
        "every entry is accounted for"
    );
    assert_eq!(
        counts.get("InexactYaml").copied().unwrap_or(0),
        2 * EXPECTED_INEXACT_YAML.len(),
        "{counts:?}"
    );
    let expected: std::collections::BTreeSet<String> = EXPECTED_INEXACT_YAML
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    assert_eq!(inexact, expected, "inexact PyYAML messages");
}

#[test]
fn fhgm_manifest_is_the_pinned_one() {
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, manifest["count"].as_u64().unwrap());
    assert_eq!(entries.len(), EXPECTED_ENTRIES);
    assert_eq!(manifest["reference"]["commit"], REFERENCE_COMMIT);
    assert_eq!(manifest["suite"]["commit"], SUITE_COMMIT);
    let ids: std::collections::BTreeSet<&str> =
        entries.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), entries.len(), "entry ids are unique");
    for digest in manifest["blobs"].as_object().unwrap().keys() {
        blob(&manifest, digest);
    }
    // Every suite vector is present, sealed and as its twin, per selection.
    let suite = manifest["suite"]["files"].as_object().unwrap();
    // 92 vectors over 88 files: some vectors share a file with another context.
    assert_eq!(suite.len(), 88, "suite files");
    let suite_entries = entries.iter().filter(|e| e["family"] == "suite").count();
    assert_eq!(suite_entries, 92 * 2 * 2);
    for (id, _) in DIVERGENCES {
        assert!(
            ids.contains(id),
            "pinned divergence {id} is a manifest entry"
        );
    }
}

#[test]
fn fhgm_guard_fails_on_tampered_expectations() {
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let entries = manifest["entries"].as_array().unwrap();
    let divergences: BTreeMap<&str, Divergence> = DIVERGENCES.iter().copied().collect();
    // The same manifest with one selection's label changed.
    let relabelled = |selection: &str| {
        let mut other = manifest.clone();
        other["selections"][selection]["label"] = "FHGM tampered".into();
        other
    };
    let relabelled = [
        ("native", relabelled("native")),
        ("draft", relabelled("draft")),
    ];
    let mut checked = 0;
    for original in entries
        .iter()
        .filter(|e| !divergences.contains_key(e["id"].as_str().unwrap()))
    {
        let outcome = check(&engine, &manifest, original).unwrap();
        if let Some(raises) = original.get("raises") {
            if outcome == Outcome::Exact {
                let mut tampered = original.clone();
                tampered["raises"]["message"] =
                    format!("{}.", raises["message"].as_str().unwrap()).into();
                assert!(check(&engine, &manifest, &tampered).is_err());
            }
            let mut tampered = original.clone();
            tampered["raises"]["type"] = "KeyError".into();
            if tampered["raises"].get("yaml_class").is_some() {
                tampered["raises"]["yaml_class"] = "builtins.KeyError".into();
            }
            assert!(check(&engine, &manifest, &tampered).is_err());
            checked += 1;
            continue;
        }
        for (key, value) in [
            ("header", json!("tampered")),
            ("checksum", json!("tampered")),
            ("base", json!("tampered")),
            ("records", json!(99_999)),
        ] {
            let mut tampered = original.clone();
            tampered["layers"][key] = value;
            assert!(check(&engine, &manifest, &tampered).is_err(), "{key}");
        }
        // Rule evidence, label and warnings are compared for every entry,
        // whatever the outcome.
        for rule in ["K1", "K2", "K3", "K4", "K5", "K6"] {
            let mut tampered = original.clone();
            tampered["layers"]["rules"][rule] = json!({"status": "reject", "reason": "tampered"});
            assert!(check(&engine, &manifest, &tampered).is_err(), "{rule}");
        }
        let selection = original["selection"].as_str().unwrap();
        let (_, other) = relabelled.iter().find(|(s, _)| *s == selection).unwrap();
        assert!(check(&engine, other, original).is_err(), "label");
        let mut tampered = original.clone();
        match original.get("warnings") {
            Some(_) => tampered.as_object_mut().unwrap().remove("warnings"),
            None => tampered
                .as_object_mut()
                .unwrap()
                .insert("warnings".into(), json!([{"message": "tampered"}])),
        };
        assert!(check(&engine, &manifest, &tampered).is_err(), "warnings");
        if outcome == Outcome::Exact {
            let mut tampered = original.clone();
            let reason = original["layers"]["reason"].as_str().unwrap_or_default();
            tampered["layers"]["reason"] = format!("{reason}.").into();
            assert!(check(&engine, &manifest, &tampered).is_err());
            let mut tampered = original.clone();
            let flipped = if original["layers"]["model"] == "pass" {
                "reject"
            } else {
                "pass"
            };
            tampered["layers"]["model"] = flipped.into();
            assert!(check(&engine, &manifest, &tampered).is_err());
            for (key, value) in [
                ("history", json!(99)),
                (
                    "pointers",
                    json!([{"modelId": "x", "verdict": "resolvable", "detail": "x"}]),
                ),
                ("snapshots", json!([{"subject": "tampered", "rules": {}}])),
            ] {
                let mut tampered = original.clone();
                tampered["layers"][key] = value;
                assert!(check(&engine, &manifest, &tampered).is_err(), "{key}");
            }
        }
        checked += 1;
    }
    assert!(checked >= 1000, "mutation sample too small: {checked}");
}

/// K3's canonical reordering by combining class agrees with the reference
/// for marks both Unicode versions know (U+0323/U+0301 in either order are
/// one model ID; `a`+U+0323+U+1AD0 and `a`+U+1AD0 stay apart), and every
/// pair whose verdict depends on newer Unicode data is a pinned divergence.
#[test]
fn k3_combining_class_reordering() {
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let mut matched = 0;
    let mut pinned = 0;
    for entry in manifest["entries"].as_array().unwrap() {
        let id = entry["id"].as_str().unwrap();
        if !id.starts_with("mutation/k3-ccc-reorder")
            && !id.starts_with("mutation/k3-unicode-after-15-1-")
        {
            continue;
        }
        match DIVERGENCES.iter().find(|(d, _)| *d == id) {
            Some((_, kind)) => {
                check_divergence(&engine, &manifest, entry, *kind).unwrap();
                pinned += 1;
            }
            None => {
                let report = run(&engine, &manifest, entry).unwrap();
                let reference = expand(&manifest, entry);
                assert_eq!(
                    layers_of(&report)["rules"]["K3"],
                    reference["rules"]["K3"],
                    "{id}"
                );
                assert!(check(&engine, &manifest, entry).is_ok(), "{id}");
                matched += 1;
            }
        }
    }
    assert_eq!(
        (matched, pinned),
        (4, 12),
        "reordering pairs under both selections"
    );
}

/// Every engine model `pass` the reference does not also give, by name:
/// decision 9 (ECMA-262 `\\s`) accepting an accession with U+0085, U+001C
/// or U+001F, carried by header and record of the carrier or of a predecessor
/// linked by an FHR annotates checksum; and an integer field holding a decimal
/// whose binary64 rounding overflows (the reference's `inf` is not an
/// integer; the exact value is), marked `python-number`.
const ALLOWED_EXTRA_PASSES: &[&str] = &[
    "mutation/b1-accession-nel-both@0.1",
    "mutation/b1-accession-nel-both@draft",
    "mutation/b1-accession-fs-both@0.1",
    "mutation/b1-accession-fs-both@draft",
    "mutation/b1-accession-us-both@0.1",
    "mutation/b1-accession-us-both@draft",
    "mutation/k6-prior-accession-nel-annotates@0.1",
    "mutation/k6-prior-accession-nel-annotates@draft",
    "mutation/k6-prior-accession-fs-annotates@0.1",
    "mutation/k6-prior-accession-fs-annotates@draft",
    "mutation/k6-prior-accession-us-annotates@0.1",
    "mutation/k6-prior-accession-us-annotates@draft",
    "mutation/number-single-overflow-max@0.1",
    "mutation/number-single-overflow-max@draft",
    "mutation/number-single-overflow@0.1",
    "mutation/number-single-overflow@draft",
    "mutation/number-total-overflow-max@0.1",
    "mutation/number-total-overflow-max@draft",
    "mutation/number-total-overflow@0.1",
    "mutation/number-total-overflow@draft",
];

/// A model `pass` from the engine is a reference `pass` too, with every
/// layer equal, except the named [`ALLOWED_EXTRA_PASSES`], each of which is
/// a pinned divergence whose exact outcome its check fixes.
#[test]
fn engine_passes_only_where_the_reference_passes() {
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let mut passes = 0;
    let mut extra = Vec::new();
    for entry in manifest["entries"].as_array().unwrap() {
        let Ok(report) = run(&engine, &manifest, entry) else {
            continue;
        };
        if !report.ok() {
            continue;
        }
        passes += 1;
        let id = entry["id"].as_str().unwrap();
        let reference_pass = entry.get("layers").is_some_and(|l| l["model"] == "pass");
        if reference_pass {
            assert!(check(&engine, &manifest, entry).is_ok(), "{id}");
        } else {
            let (_, kind) = DIVERGENCES
                .iter()
                .find(|(d, _)| *d == id)
                .unwrap_or_else(|| panic!("{id}: engine pass where the reference does not"));
            check_divergence(&engine, &manifest, entry, *kind).unwrap();
            extra.push(id);
        }
    }
    let mut allowed = ALLOWED_EXTRA_PASSES.to_vec();
    allowed.sort_unstable();
    extra.sort_unstable();
    assert_eq!(extra, allowed, "engine passes the reference does not give");
    assert!(passes >= 400, "model passes {passes}");
}

/// Exact entries whose run the divergence detectors mark anyway. The marks
/// are conservative:
/// - `unicode`: any non-ASCII `modelId` that is not fixed by NFC and NFD;
/// - `ecma-whitespace`: any header string with U+FEFF, U+001C-U+001F or
///   U+0085;
/// - `ecma-line-terminator`: any with U+000D, U+2028 or U+2029;
/// - `unicode-repr`: any message whose `repr` judged a character above
///   U+00FF;
/// - `python-number`: any header number Python's `float` reads as another
///   value, any `.inf` or `.nan`, and any integer over Python's 4,300-digit
///   limit, wherever it is (`x-number: 1.0e-400` changes nothing the
///   reference reports).
///
/// A caller falls back for these and gets the same result from the
/// reference.
const EXPECTED_CONSERVATIVE_MARKS: usize = 196;
/// Of those, the entries marked by something other than `unicode-repr`: what
/// a caller whose Python's Unicode version is the engine's table's
/// (`PY_UNICODE_VERSION`) falls back for.
const EXPECTED_CONSERVATIVE_MARKS_SAME_UNICODE: usize = 118;

/// Every pinned divergence is marked, so a caller that must behave as the
/// reference can fall back: by `divergences` (on a report or a raise), by
/// `inexact`, or by a raise whose text is not the reference's. Unmarked
/// exact entries are the rest. This proves the marks cover every pinned
/// divergence in the manifest, not that no unpinned one exists: the
/// manifest's breadth (and Tools-Python's differential tests) carry that.
#[test]
fn every_pinned_divergence_is_marked() {
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let divergences: BTreeMap<&str, Divergence> = DIVERGENCES.iter().copied().collect();
    let mut unmarked = Vec::new();
    let mut conservative = Vec::new();
    let mut same_unicode = 0;
    for entry in manifest["entries"].as_array().unwrap() {
        let id = entry["id"].as_str().unwrap();
        let result = run(&engine, &manifest, entry);
        let marked = match &result {
            Ok(report) => !report.divergences.is_empty() || !report.inexact.is_empty(),
            Err(FhgmError::Raised {
                message_exact,
                divergences,
                ..
            }) => !message_exact || !divergences.is_empty(),
            Err(_) => false,
        };
        if divergences.contains_key(id) {
            if !marked {
                unmarked.push(format!("{id}: {result:?}"));
            }
        } else {
            let marks: &[&str] = match &result {
                Ok(report) => &report.divergences,
                Err(FhgmError::Raised { divergences, .. }) => divergences,
                Err(_) => &[],
            };
            if !marks.is_empty() {
                conservative.push(id.to_owned());
            }
            if marks.iter().any(|m| *m != "unicode-repr") {
                same_unicode += 1;
            }
        }
    }
    assert!(
        unmarked.is_empty(),
        "{} pinned divergences are unmarked:\n{}",
        unmarked.len(),
        unmarked.join("\n")
    );
    assert_eq!(
        conservative.len(),
        EXPECTED_CONSERVATIVE_MARKS,
        "exact entries marked by the conservative detectors: {conservative:?}"
    );
    assert_eq!(same_unicode, EXPECTED_CONSERVATIVE_MARKS_SAME_UNICODE);
}

/// A decimal that is a shortest round-trip text but not Python's `repr`
/// (Tools#348): among equally short round-trip texts Python takes the
/// correctly rounded one, ties to even, and Rust's `{:e}` rounds a tie up.
/// `2171989563243622.3` is `…622.2` in Python, so the run is marked
/// `python-number`; Python's own text `…622.2`, which the old check marked,
/// is no longer marked.
#[test]
fn python_tie_to_even_is_marked() {
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let entry = manifest["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["id"] == "mutation/number-free-one-tenth@0.1")
        .unwrap();
    let data = String::from_utf8(blob(&manifest, entry["input"].as_str().unwrap())).unwrap();
    assert_eq!(data.matches("#~x-number: 0.1\n").count(), 1);
    let marks = |number: &str| {
        let data = data.replace("#~x-number: 0.1\n", &format!("#~x-number: {number}\n"));
        engine
            .fhgm_check_models(
                data.as_bytes(),
                &[],
                FhgmOptions {
                    enabled: true,
                    contract: FhgmContract::from_selection(Some("0.1")).unwrap(),
                },
            )
            .unwrap()
            .divergences
    };
    assert!(marks("2171989563243622.3").contains(&"python-number"));
    assert!(!marks("2171989563243622.2").contains(&"python-number"));
}

#[test]
fn d4_separates_carrier_and_history_prerequisites() {
    use fair_bioheaders_tools::FhgmVerdict::{NotRun, Pass, Reject};

    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let check = |id: &str| {
        let entry = manifest["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["id"] == id)
            .unwrap();
        let data = blob(&manifest, entry["input"].as_str().unwrap());
        let history: Vec<_> = entry["predecessors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| blob(&manifest, d.as_str().unwrap()))
            .collect();
        let options = FhgmOptions {
            enabled: true,
            contract: FhgmContract::Native,
        };
        engine
            .try_fhgm_report(
                &data,
                &history.iter().map(Vec::as_slice).collect::<Vec<_>>(),
                options,
                true,
            )
            .unwrap()
    };

    let stale = check("suite/tampered-record-bytes/sealed@0.1");
    assert_eq!(stale.model, NotRun);
    assert_eq!(stale.rules["B1"].status, Reject);
    assert_eq!(stale.rules["K1"].status, NotRun);

    let missing = check("suite/record-model-id-absent/sealed@0.1");
    assert_eq!(missing.rules["K2"].status, Reject);
    assert_eq!(missing.rules["K3"].status, NotRun);
    assert_eq!(missing.rules["K4"].status, Pass);

    let prior = check("suite/pointer-into-ambiguous-history/sealed@0.1");
    assert_eq!(prior.model, NotRun);
    assert_eq!(prior.rules["K3"].status, Pass);
    assert_eq!(prior.snapshots[0].rules["K3"].status, Reject);
    assert_eq!(prior.rules["K6"].status, NotRun);
    assert!(prior.pointers.is_empty());

    // The collision is real, but K4/K5 need no diagnostic for the IDs.
    let collision = check("mutation/k3-angstrom@0.1");
    assert_eq!(collision.rules["K3"].status, Reject);
    assert_eq!(collision.rules["K4"].status, Pass);
    assert_eq!(collision.rules["K5"].status, Pass);
    assert!(!collision.divergences.contains(&"unicode-repr"));
}
