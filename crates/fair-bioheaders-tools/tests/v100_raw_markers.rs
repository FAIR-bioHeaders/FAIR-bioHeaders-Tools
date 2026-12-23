// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P7 (T040–T042): R11 keyed to the stated version.
//!
//! In a FASTA file whose record states FHR `schemaVersion` `"3.0"` or later,
//! or FHP `"2.0"` or later, a raw `>` or `@` anywhere on an FH header line
//! (`;~`), YAML syntax and comments included, is the error
//! `R11.raw-record-marker` (FAIR-bioHeaders-Specification docs/FORMAT.md
//! R11). The header type is the one selection reports; the version is read
//! only as a string `"M.N"` and compared as numbers. Every other record (an
//! earlier version, an unreadable version, a record that does not load)
//! keeps the `R11.record-marker` warning, as do the frozen `python` and
//! `test-narrow` profiles. Ordinary `;` comments, GFA and GFF3 are never
//! checked.

mod corpus;

use corpus::C_V100;
use fair_bioheaders_tools::{
    Container, Engine, EngineBuilder, LayerStatus, Operation, Report, Severity,
};
use serde_json::Value as Json;

const ERROR: &str = "R11.raw-record-marker";
const WARNING: &str = "R11.record-marker";

const FHR_RAW_MAIN: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json";
const FHP_RAW_MAIN: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhp.json";
const FHR_V1: &str = "https://w3id.org/fair-bioheaders/fhr/v1.0.0";
const FHP_V1: &str = "https://w3id.org/fair-bioheaders/fhp/v1.0.0";

/// The R11 diagnostics of `report`: (code, severity, file line).
fn r11(report: &Report) -> Vec<(&'static str, Severity, Option<u64>)> {
    report
        .diagnostics
        .iter()
        .filter(|d| d.rule == Some("R11"))
        .map(|d| (d.code, d.severity, d.location.header_line))
        .collect()
}

fn codes(report: &Report) -> Vec<&'static str> {
    r11(report).into_iter().map(|(code, _, _)| code).collect()
}

fn r11_messages(report: &Report) -> Vec<&str> {
    report
        .diagnostics
        .iter()
        .filter(|d| d.rule == Some("R11"))
        .map(|d| d.message.as_str())
        .collect()
}

/// The validate report of `bytes`, after checking that verify (which adds
/// the checksum layer) gives the same R11 diagnostics, word for word.
fn validate(engine: &Engine, container: Container, bytes: &[u8]) -> Report {
    let report = engine
        .verify_bytes(Operation::Validate, container, bytes)
        .expect("report");
    let verified = engine
        .verify_bytes(Operation::Verify, container, bytes)
        .expect("report");
    assert_eq!(r11(&verified), r11(&report), "verify vs validate");
    assert_eq!(
        r11_messages(&verified),
        r11_messages(&report),
        "verify vs validate"
    );
    report
}

fn error_messages(report: &Report) -> Vec<&str> {
    report
        .diagnostics
        .iter()
        .filter(|d| d.code == ERROR)
        .map(|d| d.message.as_str())
        .collect()
}

const TAIL: &str =
    " (an error from FHR 3.0 and FHP 2.0; FAIR-bioHeaders-Specification docs/FORMAT.md R11)";

/// A small header with one raw `>` and `@` on the `documentation` line
/// (header line 4, file line 5 after an ordinary comment line).
fn header(prefix: &str, schema: &str, version: &str) -> String {
    format!(
        "{c} ordinary comment\n\
         {prefix}schema: {schema}\n\
         {prefix}schemaVersion: {version}\n\
         {prefix}genome: Synthetic genome\n\
         {prefix}documentation: 'contact someone@example.org; contigs > 1000 bp'\n",
        c = if prefix == ";~" { ";" } else { "#" },
    )
}

fn fasta(schema: &str, version: &str) -> Vec<u8> {
    format!("{}>c1\nACGT\n", header(";~", schema, version)).into_bytes()
}

/// The vectors of the pinned v1.0.0 manifest, by id.
fn vectors() -> Option<(std::path::PathBuf, Vec<Json>)> {
    let root = corpus::locate(&C_V100)?;
    let manifest = corpus::manifest(&root, &C_V100);
    let vectors = manifest["vectors"].as_array().unwrap().clone();
    Some((root, vectors))
}

fn run_vector(engine: &Engine, root: &std::path::Path, vectors: &[Json], id: &str) -> Report {
    let vector = vectors
        .iter()
        .find(|v| v["id"] == id)
        .unwrap_or_else(|| panic!("{id} not in the manifest"));
    corpus::check_vector(engine, root, vector).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The file lines of the FH header lines (`;~` before the first record)
/// holding a raw `>` or `@` after the prefix.
fn marker_lines(bytes: &[u8]) -> Vec<u64> {
    let mut out = Vec::new();
    for (index, line) in bytes.split(|b| *b == b'\n').enumerate() {
        if line.starts_with(b">") {
            break;
        }
        if let Some(body) = line.strip_prefix(b";~") {
            if body.contains(&b'>') || body.contains(&b'@') {
                out.push(index as u64 + 1);
            }
        }
    }
    out
}

/// The eight invalid R11 vectors: each line with a raw marker gets exactly
/// one `R11.raw-record-marker` error at its file line, and nothing else is
/// an error (the file is invalid by R11 alone).
#[test]
fn v100_invalid_r11_vectors() {
    let Some((root, vectors)) = vectors() else {
        return;
    };
    let engine = Engine::new().expect("engine");
    let invalid: Vec<&Json> = vectors
        .iter()
        .filter(|v| v["expected"] == "invalid" && v["rule"] == "R11")
        .collect();
    let ids: Vec<&str> = invalid.iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "fasta-fhr3-raw-record-markers",
            "fasta-fhr3-raw-greater-than",
            "fasta-fhr3-raw-at-sign",
            "fhp-fasta-fhp2-raw-record-markers",
            "fasta-schema-raw-main-version-3-0-raw-record-markers",
            "fasta-fhr3-folded-scalar-indicator",
            "fasta-fhr3-comment-at-sign",
            "fhp-fasta-fhp2-comment-at-sign",
        ]
    );
    for vector in invalid {
        let id = vector["id"].as_str().unwrap();
        let bytes = std::fs::read(
            root.join("conformance")
                .join(vector["file"].as_str().unwrap()),
        )
        .unwrap();
        let report = run_vector(&engine, &root, &vectors, id);
        let lines = marker_lines(&bytes);
        assert!(!lines.is_empty(), "{id}");
        assert_eq!(
            r11(&report),
            lines
                .iter()
                .map(|n| (ERROR, Severity::Error, Some(*n)))
                .collect::<Vec<_>>(),
            "{id}"
        );
        let errors: Vec<&str> = report
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.code)
            .collect();
        assert!(errors.iter().all(|c| *c == ERROR), "{id}: {errors:?}");
        // Verify (with the checksum) agrees with validate.
        let validated = validate(
            &engine,
            corpus::container_for(vector["format"].as_str().unwrap()).unwrap(),
            &bytes,
        );
        assert_eq!(validated.outcome, report.outcome, "{id}");
        assert_eq!(r11(&validated), r11(&report), "{id}");
    }
}

/// The exact error texts: the warning's opening words, advice that
/// follows where the character sits (FORMAT.md R11) and the keyed note.
#[test]
fn v100_error_message() {
    let Some((root, vectors)) = vectors() else {
        return;
    };
    let engine = Engine::new().expect("engine");
    let report = run_vector(&engine, &root, &vectors, "fasta-fhr3-raw-record-markers");
    let error = report.first_error().expect("an error");
    assert_eq!(error.code, ERROR);
    assert_eq!(error.rule, Some("R11"));
    assert_eq!(error.layer.as_str(), "family");
    assert_eq!(
        error.message,
        "FHR header line 14 contains a raw '>' and '@': kseq-based FASTA readers start a record there; \
         write \\x3E and \\x40 in a double-quoted value instead (an error from FHR 3.0 and FHP 2.0; \
         FAIR-bioHeaders-Specification docs/FORMAT.md R11)"
    );
    for (id, expected) in [
        (
            "fasta-fhr3-raw-at-sign",
            "FHR header line 14 contains a raw '@': kseq-based FASTA readers start a record there; \
             write \\x40 in a double-quoted value instead",
        ),
        (
            "fasta-fhr3-folded-scalar-indicator",
            "FHR header line 14 contains a raw '>': kseq-based FASTA readers start a record there; \
             write the value as a literal block ('|') or a quoted scalar, not a folded block scalar ('>')",
        ),
        (
            "fasta-fhr3-comment-at-sign",
            "FHR header line 7 contains a raw '@': kseq-based FASTA readers start a record there; \
             remove '@' from the YAML comment",
        ),
        (
            "fhp-fasta-fhp2-comment-at-sign",
            "FHP header line 8 contains a raw '@': kseq-based FASTA readers start a record there; \
             remove '@' from the YAML comment",
        ),
        (
            "fhp-fasta-fhp2-raw-record-markers",
            "FHP header line 16 contains a raw '>' and '@': kseq-based FASTA readers start a record \
             there; write \\x3E and \\x40 in a double-quoted value instead",
        ),
    ] {
        let report = run_vector(&engine, &root, &vectors, id);
        assert_eq!(
            error_messages(&report),
            [format!("{expected}{TAIL}")],
            "{id}"
        );
    }
}

/// The advice by place, on synthetic lines; several places on one line
/// are advised in the order folded, block content, value, comment. The
/// warning keeps its one wording everywhere.
#[test]
fn error_advice_by_place() {
    let engine = Engine::new().expect("engine");
    let open = "kseq-based FASTA readers start a record there; ";
    let file = |lines: &str| {
        format!(";~schema: {FHR_V1}\n;~schemaVersion: '3.0'\n{lines}>c1\nACGT\n").into_bytes()
    };
    for (lines, expected) in [
        (
            ";~documentation: 'contigs > 1000 bp'\n",
            vec![format!(
                "FHR header line 3 contains a raw '>': {open}write \\x3E in a double-quoted value instead"
            )],
        ),
        (
            ";~documentation: contact someone@example.org\n",
            vec![format!(
                "FHR header line 3 contains a raw '@': {open}write \\x40 in a double-quoted value instead"
            )],
        ),
        (
            ";~documentation: >\n;~  folded text\n",
            vec![format!(
                "FHR header line 3 contains a raw '>': {open}write the value as a literal block ('|') or a quoted scalar, not a folded block scalar ('>')"
            )],
        ),
        (
            ";~documentation: >+\n;~  folded text\n",
            vec![format!(
                "FHR header line 3 contains a raw '>': {open}write the value as a literal block ('|') or a quoted scalar, not a folded block scalar ('>')"
            )],
        ),
        (
            ";~documentation: >2\n;~  folded text\n",
            vec![format!(
                "FHR header line 3 contains a raw '>': {open}write the value as a literal block ('|') or a quoted scalar, not a folded block scalar ('>')"
            )],
        ),
        (
            ";~documentation: |\n;~  contigs > 1000 bp, ask @someone\n",
            vec![format!(
                "FHR header line 4 contains a raw '>' and '@': {open}a block scalar cannot escape '>' and '@': write the value as a double-quoted scalar with \\x3E and \\x40 instead"
            )],
        ),
        (
            ";~documentation: >-  # by @someone\n;~  text with > in it\n",
            vec![
                format!(
                    "FHR header line 3 contains a raw '>' and '@': {open}write the value as a literal block ('|') or a quoted scalar, not a folded block scalar ('>'); remove '@' from the YAML comment"
                ),
                format!(
                    "FHR header line 4 contains a raw '>': {open}a block scalar cannot escape '>': write the value as a double-quoted scalar with \\x3E instead"
                ),
            ],
        ),
        (
            ";~documentation: 'a > b'  # ask @someone\n",
            vec![format!(
                "FHR header line 3 contains a raw '>' and '@': {open}write \\x3E in a double-quoted value instead; remove '@' from the YAML comment"
            )],
        ),
        (
            ";~documentation: 'a # b @c'\n",
            vec![format!(
                "FHR header line 3 contains a raw '@': {open}write \\x40 in a double-quoted value instead"
            )],
        ),
    ] {
        let report = validate(&engine, Container::Fasta, &file(lines));
        let expected: Vec<String> = expected.into_iter().map(|e| format!("{e}{TAIL}")).collect();
        assert_eq!(error_messages(&report), expected, "{lines}");
    }
    // The same lines stating "2.1" warn in the one existing wording.
    let report = validate(
        &engine,
        Container::Fasta,
        format!(
            ";~schema: {FHR_RAW_MAIN}\n;~schemaVersion: '2.1'\n;~documentation: >-  # by @someone\n;~  text\n>c1\nACGT\n"
        )
        .as_bytes(),
    );
    assert_eq!(
        r11_messages(&report),
        [
            "FHR header line 3 contains a raw '>' and '@': kseq-based FASTA readers start a record there; \
          write \\x3E and \\x40 in a double-quoted value instead (FAIR-bioHeaders-Specification docs/FORMAT.md R11)"
        ]
    );
    // FHP files name FHP in the error, from the selected type.
    let report = validate(&engine, Container::FhpFasta, &fasta(FHP_V1, "'2.0'"));
    assert!(
        error_messages(&report)[0].starts_with("FHP header line 4 contains a raw '>' and '@': "),
        "{:?}",
        error_messages(&report)
    );
}

/// When the schema fails too, the Family layer fails and each marked line
/// gets exactly one R11 error.
#[test]
fn family_fails_beside_schema_errors() {
    let engine = Engine::new().expect("engine");
    let bytes = format!(
        ";~schema: {FHR_V1}\n\
         ;~schemaVersion: '3.0'\n\
         ;~genome: Synthetic genome\n\
         ;~masking: not-a-masking-value\n\
         ;~documentation: 'contigs > 1000 bp'  # ask @someone\n\
         ;~version: '1.0.0'\n\
         ;~identifier: ['x@y']\n\
         >c1\nACGT\n"
    );
    for operation in [Operation::Validate, Operation::Verify] {
        let report = engine
            .verify_bytes(operation, Container::Fasta, bytes.as_bytes())
            .unwrap();
        let status = |layer: &str| {
            report
                .layers
                .iter()
                .find(|l| l.layer.as_str() == layer)
                .map(|l| l.status)
        };
        assert_eq!(status("schema"), Some(LayerStatus::Fail));
        assert_eq!(status("family"), Some(LayerStatus::Fail));
        assert_eq!(
            r11(&report),
            [
                (ERROR, Severity::Error, Some(5)),
                (ERROR, Severity::Error, Some(7))
            ],
            "{operation:?}"
        );
    }
}

/// Valid R11 vectors: the escaped values, an ordinary `;` comment with
/// markers before an FHR 3.0 header, and raw markers in GFA and FHGFF3 2.0
/// headers give no R11 diagnostic at all; records stating 2.x keep the
/// warning.
#[test]
fn v100_valid_r11_vectors() {
    let Some((root, vectors)) = vectors() else {
        return;
    };
    let engine = Engine::new().expect("engine");
    for id in [
        "fasta-escaped-record-markers",
        "fhp-fasta-escaped-record-markers-canonical-parent",
        "fasta-fhr3-escaped-record-markers",
        "fhp-fasta-fhp2-escaped-record-markers",
        "fasta-fhr3-comment-record-markers",
        "gfa-fhr3-raw-record-markers",
        "fhgff3-fhgff3v2-raw-record-markers",
    ] {
        let report = run_vector(&engine, &root, &vectors, id);
        assert!(r11(&report).is_empty(), "{id}: {:?}", r11(&report));
    }
    for id in [
        "fasta-raw-record-markers",
        "fasta-schema-raw-main-version-2-1-raw-record-markers",
        "fasta-schema-other-value-version-2-1-raw-record-markers",
    ] {
        let report = run_vector(&engine, &root, &vectors, id);
        let found = r11(&report);
        assert!(!found.is_empty(), "{id}");
        assert!(
            found
                .iter()
                .all(|(code, severity, _)| *code == WARNING && *severity == Severity::Warning),
            "{id}: {found:?}"
        );
    }
}

/// The stated version, read as `"M.N"` and compared as numbers.
#[test]
fn keyed_to_the_stated_version() {
    let engine = Engine::new().expect("engine");
    let error = [ERROR];
    let warning = [WARNING];
    for (schema, version, expected) in [
        (FHR_V1, "'3.0'", &error),
        (FHR_RAW_MAIN, "'3.0'", &error),
        (FHR_V1, "'3.1'", &error),
        // Numeric, not string, comparison: "10.0" < "3.0" and
        // "3.10" < "3.9" as strings.
        (FHR_V1, "'10.0'", &error),
        (FHR_V1, "'3.10'", &error),
        (FHR_RAW_MAIN, "'10.0'", &error),
        (FHR_RAW_MAIN, "'3.10'", &error),
        // Earlier versions: a v1.0.0 URL with "2.1" (V3 selects v1.0.0,
        // which rejects "2.1"), raw-main by V8, and "2.10".
        (FHR_V1, "'2.1'", &warning),
        (FHR_RAW_MAIN, "'2.1'", &warning),
        (FHR_V1, "'2.10'", &warning),
        // Unreadable versions: never the error.
        (FHR_V1, "'3'", &warning),
        (FHR_V1, "3", &warning),
        (FHR_V1, "3.0", &warning),
        (FHR_V1, "'03.0'", &warning),
        (FHR_V1, "'3.00'", &warning),
        (FHR_V1, "'3.0.0'", &warning),
        (FHR_V1, "' 3.0'", &warning),
        (FHR_V1, "'+3.0'", &warning),
        (FHR_V1, "null", &warning),
        (FHR_V1, "['3.0']", &warning),
        // Huge versions still compare as numbers (no 64-bit limit).
        (FHR_V1, "'99999999999999999999.0'", &error),
        (FHR_V1, "'3.99999999999999999999'", &error),
        (FHR_V1, "'2.99999999999999999999'", &warning),
    ] {
        let report = validate(&engine, Container::Fasta, &fasta(schema, version));
        assert_eq!(
            r11(&report),
            vec![(
                expected[0],
                if expected[0] == ERROR {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                Some(5)
            )],
            "{schema} {version}"
        );
        assert_eq!(report.outcome.as_str(), "invalid", "{schema} {version}");
    }
    // A missing schemaVersion.
    let bytes = format!(
        ";~schema: {FHR_V1}\n;~genome: Synthetic genome\n;~documentation: 'a > b'\n>c1\nACGT\n"
    );
    assert_eq!(
        codes(&validate(&engine, Container::Fasta, bytes.as_bytes())),
        [WARNING]
    );
}

/// The header type is the one selection reports: FHP from 2.0, FHR from
/// 3.0, and a `schema` value V5 reads as FHR is FHR whatever it names.
#[test]
fn keyed_to_the_selected_type() {
    let engine = Engine::new().expect("engine");
    for (container, schema, version, expected) in [
        (Container::FhpFasta, FHP_V1, "'2.0'", ERROR),
        (Container::FhpFasta, FHP_RAW_MAIN, "'2.0'", ERROR),
        (Container::FhpFasta, FHP_V1, "'2.10'", ERROR),
        (Container::FhpFasta, FHP_V1, "'1.5'", WARNING),
        (Container::FhpFasta, FHP_RAW_MAIN, "'1.2'", WARNING),
        (Container::FhpFasta, FHP_V1, "'2'", WARNING),
        // FHR's threshold is 3.0: "2.0" is an earlier FHR major.
        (Container::Fasta, FHR_V1, "'2.0'", WARNING),
        (
            Container::Fasta,
            "https://w3id.org/fair-bioheaders/fhp/latest",
            "'2.0'",
            WARNING,
        ),
        (
            Container::Fasta,
            "https://example.org/my-profile.json",
            "'3.0'",
            ERROR,
        ),
    ] {
        let report = validate(&engine, container, &fasta(schema, version));
        assert_eq!(codes(&report), [expected], "{schema} {version}");
    }
}

/// A record that does not load, or a selection that fails, keeps the
/// warning.
#[test]
fn unloaded_or_unselected_records_warn() {
    let engine = Engine::new().expect("engine");
    // YAML that does not load.
    let bytes = format!(
        ";~schema: {FHR_V1}\n;~schemaVersion: '3.0'\n;~genome: [unclosed\n;~documentation: 'a > b'\n>c1\nACGT\n"
    );
    let report = validate(&engine, Container::Fasta, bytes.as_bytes());
    assert_eq!(codes(&report), [WARNING]);
    // An unsupported release (V4).
    let report = validate(
        &engine,
        Container::Fasta,
        &fasta("https://w3id.org/fair-bioheaders/fhr/v9.0.0", "'3.0'"),
    );
    assert_eq!(report.outcome.as_str(), "unsupported");
    assert_eq!(codes(&report), [WARNING]);
    // `python` does not list the prepared v1.0.0: a v1.0.0 citation is an
    // unsupported version there (V4) and keeps the warning.
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let report = validate(&python, Container::Fasta, &fasta(FHR_V1, "'3.0'"));
    assert!(report.selection.is_none());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "V4.unsupported-version")
    );
    assert_eq!(codes(&report), [WARNING]);
    // Outside the profile: `test-narrow` stops at v0.6.0, so a v0.8.0
    // citation stating "3.0" is NOTRUN.outside-profile and keeps the
    // warning.
    let narrow = EngineBuilder::new().profile("test-narrow").build().unwrap();
    let report = validate(
        &narrow,
        Container::Fasta,
        &fasta("https://w3id.org/fair-bioheaders/fhr/v0.8.0", "'3.0'"),
    );
    assert!(report.selection.is_none());
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.code == "NOTRUN.outside-profile")
    );
    assert_eq!(codes(&report), [WARNING]);
}

/// Several lines: one error per line, at that line, numbered as header
/// lines in the message; a folded scalar indicator and a YAML comment
/// count.
#[test]
fn every_marked_line() {
    let engine = Engine::new().expect("engine");
    let bytes = format!(
        ";~schema: {FHR_V1}\n\
         ;~schemaVersion: '3.0'\n\
         ;~genome: Synthetic genome  # ask @someone\n\
         ;~documentation: >-\n\
         ;~  folded text\n\
         ;~version: '1.0.0'\n\
         >c1\nACGT\n"
    );
    let report = validate(&engine, Container::Fasta, bytes.as_bytes());
    assert_eq!(
        r11(&report),
        [
            (ERROR, Severity::Error, Some(3)),
            (ERROR, Severity::Error, Some(4))
        ]
    );
    let messages: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.code == ERROR)
        .map(|d| d.message.as_str())
        .collect();
    assert!(messages[0].starts_with("FHR header line 3 contains a raw '@':"));
    assert!(messages[1].starts_with("FHR header line 4 contains a raw '>':"));
}

/// Ordinary `;` comment lines are not FH header lines: never R11, in
/// any version.
#[test]
fn ordinary_comment_lines_are_not_checked() {
    let engine = Engine::new().expect("engine");
    let bytes = format!(
        "; a comment with > and @\n;~schema: {FHR_V1}\n;~schemaVersion: '3.0'\n;~genome: Synthetic genome\n>c1\nACGT\n"
    );
    let report = validate(&engine, Container::Fasta, bytes.as_bytes());
    assert!(r11(&report).is_empty(), "{:?}", r11(&report));
}

/// GFA and GFF3 headers are not FASTA headers: R11 never applies.
#[test]
fn gfa_and_gff3_are_not_checked() {
    let engine = Engine::new().expect("engine");
    let gfa = format!("{}H\tVN:Z:1.0\n", header("#~", FHR_V1, "'3.0'"));
    assert!(r11(&validate(&engine, Container::Gfa, gfa.as_bytes())).is_empty());
    let gff3 = format!(
        "##gff-version 3\n{}",
        header(
            "#~",
            "https://w3id.org/fair-bioheaders/fhgff3/v1.0.0",
            "'2.0'"
        )
        .replace("genome", "annotation")
    );
    assert!(r11(&validate(&engine, Container::Gff3, gff3.as_bytes())).is_empty());
}

/// The frozen profiles keep the warning for every stated version: their
/// current contracts predate the rule.
#[test]
fn frozen_profiles_keep_the_warning() {
    for profile in ["python", "test-narrow"] {
        let engine = EngineBuilder::new().profile(profile).build().unwrap();
        for (schema, version) in [
            (FHR_RAW_MAIN, "'3.0'"),
            (FHR_RAW_MAIN, "'10.0'"),
            (FHR_RAW_MAIN, "'2.1'"),
            (FHR_V1, "'3.0'"),
            ("https://example.org/my-profile.json", "'3.0'"),
        ] {
            let report = validate(&engine, Container::Fasta, &fasta(schema, version));
            assert_eq!(codes(&report), [WARNING], "{profile} {schema} {version}");
        }
        let report = validate(&engine, Container::FhpFasta, &fasta(FHP_RAW_MAIN, "'2.0'"));
        assert_eq!(codes(&report), [WARNING], "{profile} FHP");
    }
}
