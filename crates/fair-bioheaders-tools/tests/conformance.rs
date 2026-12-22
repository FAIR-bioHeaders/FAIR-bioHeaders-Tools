// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! L1 conformance (Tools#208 section 2): the frozen v0.6.0 suite and the
//! pinned current suite, decided only against the specification manifests.

mod corpus;

use corpus::{C_FROZEN, C_HIST, C_SOURCE, C_V100, OUTSIDE_ENGINE, Pin, Run};
use fair_bioheaders_tools::{Engine, EngineBuilder};
use serde_json::Value as Json;
use std::collections::BTreeMap;

/// A retired historical expectation: (historical expected, rule, the
/// SHA-256 of the historical bytes the crosswalk retires).
type Retired = BTreeMap<String, (String, String, String)>;

/// Retired historical expectations from the pinned crosswalk (C-HIST).
fn crosswalk() -> Retired {
    let root = corpus::locate(&C_HIST).expect("crosswalk checkout");
    let json = corpus::manifest(&root, &C_HIST);
    json["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap().to_owned(),
                (
                    c["expected"].as_str().unwrap().to_owned(),
                    c["rule"].as_str().unwrap_or_default().to_owned(),
                    c["oldSha256"].as_str().unwrap_or_default().to_owned(),
                ),
            )
        })
        .collect()
}

fn run_suite(
    pin: &Pin,
    expected_run: usize,
    expected_not_run: usize,
    retired: Option<&Retired>,
) -> Run {
    let Some(root) = corpus::locate(pin) else {
        return Run::default();
    };
    let manifest = corpus::manifest(&root, pin);
    let engine = Engine::new().expect("engine");
    let mut run = Run::default();
    for vector in manifest["vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let format = vector["format"].as_str().unwrap();
        if OUTSIDE_ENGINE.contains(&format) {
            run.not_run(format, id, &format!("outside-engine-scope:{format}"));
            continue;
        }
        let result = corpus::check_vector(&engine, &root, vector).map(|_| ());
        // A retired historical expectation counts as superseded only when the
        // pinned crosswalk retires exactly this id and these bytes for R4 and
        // the engine rejects them under R4; anything else is a failure.
        if let (Err(_), Some(retired)) = (&result, retired) {
            if let Some((expected, rule, old_sha256)) = retired.get(id) {
                let bytes = std::fs::read(
                    root.join("conformance")
                        .join(vector["file"].as_str().unwrap()),
                )
                .unwrap();
                let container = corpus::container_for(format).unwrap();
                let report = engine
                    .verify_bytes(fair_bioheaders_tools::Operation::Verify, container, &bytes)
                    .unwrap();
                let r4 = report
                    .first_error()
                    .is_some_and(|d| d.code == "R4.non-canonical-checksum");
                let same_bytes = corpus::sha256_hex(&bytes) == *old_sha256;
                if expected == vector["expected"].as_str().unwrap()
                    && rule == "R4"
                    && same_bytes
                    && r4
                {
                    run.superseded(format, id);
                    continue;
                }
            }
        }
        run.record(format, id, result);
    }
    let receipt = run.write_receipt(pin, &engine);
    let (total, ran, passed, failed) = run.totals();
    eprintln!(
        "{}: total {total}, run {ran}, passed {passed}, failed {failed}; receipt {}",
        pin.label,
        receipt.display()
    );
    // Two-way accounting: every manifest vector is either run or declared NOT_RUN.
    assert_eq!(
        total, pin.count,
        "{}: vectors accounted for differ from the manifest",
        pin.label
    );
    assert_eq!(run.executed.len() + run.declared_not_run.len(), pin.count);
    assert!(ran > 0, "{}: zero vectors executed", pin.label);
    assert_eq!(
        run.declared_not_run.len(),
        expected_not_run,
        "{}: declared NOT_RUN count",
        pin.label
    );
    assert_eq!(ran, expected_run, "{}: executed count", pin.label);
    assert!(
        run.failures.is_empty(),
        "{}: {} failures:\n{}",
        pin.label,
        run.failures.len(),
        run.failures.join("\n")
    );
    assert_eq!(passed + run.superseded.len(), expected_run);
    run
}

/// G1 item 1, decided (option A, specification#296 comment 7206358624): the
/// frozen receipt is exactly 198 passed + 30 superseded-by-crosswalk + 63
/// NOT_RUN. The 30 are the valid vectors with the non-canonical historical
/// parent placeholder; each must be retired by the pinned crosswalk (id,
/// expectation and bytes) and rejected under R4, and the superseded set must
/// equal the crosswalk's valid retirements present in the frozen manifest.
#[test]
fn frozen_v060_suite() {
    let Some(root) = corpus::locate(&C_FROZEN) else {
        return;
    };
    let retired = crosswalk();
    let run = run_suite(&C_FROZEN, 228, 63, Some(&retired));
    let (_, _, passed, _) = run.totals();
    assert_eq!(passed, 198, "frozen passes");
    assert_eq!(run.superseded.len(), 30, "frozen superseded-by-crosswalk");
    let manifest = corpus::manifest(&root, &C_FROZEN);
    let in_manifest: std::collections::BTreeSet<&str> = manifest["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    let valid_retired: std::collections::BTreeSet<&str> = retired
        .iter()
        .filter(|(id, (expected, _, _))| expected == "valid" && in_manifest.contains(id.as_str()))
        .map(|(id, _)| id.as_str())
        .collect();
    let superseded: std::collections::BTreeSet<&str> =
        run.superseded.iter().map(String::as_str).collect();
    assert_eq!(superseded, valid_retired, "superseded set vs crosswalk");
    let _: Option<Json> = None;
}

/// G1 item 2: all 254 run vectors pass (Clarification Q3).
#[test]
fn current_34bbe21a_suite() {
    let run = run_suite(&C_SOURCE, 254, 65, None);
    assert!(run.superseded.is_empty());
}

/// A vector of the prepared v1.0.0 suite the engine is known to get wrong
/// until a later PR of specs/020 lands.
struct Gap {
    id: &'static str,
    /// The specs/020 PR that fixes it.
    owner: &'static str,
    reason: &'static str,
    /// The exact wrong outcome observed (`check_vector`'s message): any other
    /// failure of a listed vector is a new failure, not the known gap.
    observed: &'static str,
}

/// The known gaps. The suite fails when a listed vector passes or fails
/// differently, so each PR removes its own entries, and engine 0.11.0 (P13)
/// requires the list to be empty.
const V100_GAPS: &[Gap] = &[
    Gap {
        id: "fasta-schema-raw-main-version-3-0-raw-record-markers",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-raw-record-markers",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-raw-greater-than",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-raw-at-sign",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-folded-scalar-indicator",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-comment-at-sign",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fhp-fasta-fhp2-raw-record-markers",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fhp-fasta-fhp2-comment-at-sign",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
];

/// specs/020: the prepared v1.0.0 suite at the pinned #331 head, read by
/// the default `family-1` profile (raw-main reads as v1.0.0, V8 reads
/// earlier majors). Every run vector passes or is a listed gap.
#[test]
fn prepared_v100_suite() {
    let pin = &C_V100;
    let Some(root) = corpus::locate(pin) else {
        return;
    };
    let manifest = corpus::manifest(&root, pin);
    // The bundled v1.0.0 bytes are this checkout's (review L3).
    let bundle: Json =
        serde_json::from_str(fair_bioheaders_tools_bundles::BUNDLE_JSON).expect("bundle.json");
    for (kind, path) in [
        ("FHR", "fhr.json"),
        ("FHP", "fhp.json"),
        ("FHGFF3", "fhgff3.json"),
    ] {
        let file = bundle["releases"]["v1.0.0"][kind]
            .as_str()
            .expect("v1.0.0 row");
        let entry = &bundle["files"][file];
        let bytes = std::fs::read(root.join(path)).expect("contract in the checkout");
        assert_eq!(
            entry["sha256"].as_str(),
            Some(corpus::sha256_hex(&bytes).as_str()),
            "{file} vs {path} at {}",
            pin.commit
        );
        assert_eq!(entry["commit"].as_str(), Some(pin.commit), "{file}");
    }
    if let Some(prepared) = bundle["prepared"].get("v1.0.0") {
        assert_eq!(
            prepared["commit"].as_str(),
            Some(pin.commit),
            "prepared commit vs C_V100"
        );
    }
    let engine = EngineBuilder::new().build().expect("engine");
    assert_eq!(engine.provenance().profile_id, "family-1");
    let gaps: BTreeMap<&str, &Gap> = V100_GAPS.iter().map(|g| (g.id, g)).collect();
    assert_eq!(gaps.len(), V100_GAPS.len(), "duplicate gap ids");
    let mut run = Run::default();
    let mut gapped = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for vector in manifest["vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let format = vector["format"].as_str().unwrap();
        seen.insert(id);
        if OUTSIDE_ENGINE.contains(&format) {
            run.not_run(format, id, &format!("outside-engine-scope:{format}"));
            continue;
        }
        let result = corpus::check_vector(&engine, &root, vector).map(|_| ());
        match (gaps.get(id), result) {
            (Some(gap), Err(message)) if message == gap.observed => {
                gapped.push(id.to_owned());
                run.not_run(format, id, "known-gap:specs/020");
            }
            (Some(gap), Err(message)) => run.record(
                format,
                id,
                Err(format!(
                    "fails differently from its {} gap ({}): {message}; expected {}",
                    gap.owner, gap.reason, gap.observed
                )),
            ),
            (Some(gap), Ok(())) => run.record(
                format,
                id,
                Err(format!(
                    "passes now; remove its {} entry from V100_GAPS",
                    gap.owner
                )),
            ),
            (None, result) => run.record(format, id, result),
        }
    }
    for id in gaps.keys() {
        assert!(
            seen.contains(id),
            "V100_GAPS names {id}, which the manifest lacks"
        );
    }
    let receipt = run.write_receipt(pin, &engine);
    let (total, ran, passed, failed) = run.totals();
    eprintln!(
        "{}: total {total}, run {ran}, passed {passed}, failed {failed}, known gaps {}; receipt {}",
        pin.label,
        gapped.len(),
        receipt.display()
    );
    assert_eq!(total, pin.count, "{}: vectors accounted for", pin.label);
    assert!(
        run.failures.is_empty(),
        "{}: {} failures:\n{}",
        pin.label,
        run.failures.len(),
        run.failures.join("\n")
    );
    assert_eq!(gapped.len(), V100_GAPS.len());
    assert_eq!(
        run.declared_not_run.len(),
        69 + V100_GAPS.len(),
        "NOT_RUN count"
    );
    assert_eq!(ran, 409 - V100_GAPS.len(), "executed count");
}

/// specs/020 P2 (T021a, T022): what the v1.0.0 vectors select under the
/// default `family-1` profile. The V8 vectors read v0.8.0 by rule V8 and
/// carry the `V8.earlier-major` warning (the manifest lists no warnings for
/// them, so this checks it directly); the FHR 3.0 `schema` pattern, not V5,
/// rejects a V5 value and a trailing line feed.
#[test]
fn v100_selection_by_vector() {
    let pin = &C_V100;
    let Some(root) = corpus::locate(pin) else {
        return;
    };
    let manifest = corpus::manifest(&root, pin);
    let engine = Engine::new().expect("engine");
    let vector = |id: &str| -> Json {
        manifest["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("{id} not in the manifest"))
            .clone()
    };
    let report = |id: &str| corpus::check_vector(&engine, &root, &vector(id)).unwrap();
    let v8_warnings = |r: &fair_bioheaders_tools::Report| {
        r.diagnostics
            .iter()
            .filter(|d| d.code == "V8.earlier-major")
            .count()
    };
    for (id, kind, file) in [
        ("fasta-schema-raw-main-version-2-1", "FHR", "fhr-2.1.json"),
        (
            "fasta-schema-other-value-version-2-1",
            "FHR",
            "fhr-2.1.json",
        ),
        (
            "fasta-schema-raw-main-version-2-1-raw-record-markers",
            "FHR",
            "fhr-2.1.json",
        ),
        (
            "fasta-schema-other-value-version-2-1-raw-record-markers",
            "FHR",
            "fhr-2.1.json",
        ),
        (
            "fhp-fasta-schema-raw-main-version-1-0",
            "FHP",
            "fhp-1.2.json",
        ),
        (
            "fhp-fasta-schema-raw-main-version-1-1",
            "FHP",
            "fhp-1.2.json",
        ),
        (
            "fhp-fasta-schema-raw-main-version-1-2",
            "FHP",
            "fhp-1.2.json",
        ),
        (
            "fhgff3-schema-raw-main-version-1-0",
            "FHGFF3",
            "fhgff3-1.2.json",
        ),
        (
            "fhgff3-schema-raw-main-version-1-1",
            "FHGFF3",
            "fhgff3-1.2.json",
        ),
        (
            "fhgff3-schema-raw-main-version-1-2",
            "FHGFF3",
            "fhgff3-1.2.json",
        ),
    ] {
        let r = report(id);
        let selection = r.selection.as_ref().expect(id);
        assert_eq!(
            (
                selection.header_type.as_str(),
                selection.release.as_str(),
                selection.schema_file.as_str(),
                selection.rule
            ),
            (kind, "v0.8.0", file, "V8"),
            "{id}"
        );
        assert_eq!(v8_warnings(&r), 1, "{id}");
        let warning = r
            .diagnostics
            .iter()
            .find(|d| d.code == "V8.earlier-major")
            .unwrap();
        assert_eq!(
            warning.location.json_pointer.as_deref(),
            Some("/schema"),
            "{id}"
        );
    }
    // Not covered by V8: V1/V5 apply and the current contract rejects them.
    for (id, rule) in [
        ("fasta-schema-raw-main-version-3-0", "V1"),
        ("fasta-schema-raw-main-version-2-5", "V1"),
        ("fasta-schema-raw-main-version-2-01", "V1"),
        ("fasta-schema-raw-main-version-string-1-0", "V1"),
        ("fhp-fasta-schema-raw-main-version-1-5", "V1"),
        ("fasta-fhr3-schema-other-value", "V5"),
        ("fasta-fhr3-schema-trailing-newline", "V5"),
    ] {
        let r = report(id);
        let selection = r.selection.as_ref().expect(id);
        assert_eq!(
            (selection.release.as_str(), selection.rule),
            ("v1.0.0", rule),
            "{id}"
        );
        assert_eq!(v8_warnings(&r), 0, "{id}");
    }
    // T021a: the FHR 3.0 `schema` pattern rejects a V5 value and a trailing
    // line feed (they were rejected by v0.8.0's schemaVersion before). The
    // line feed also fails the not-line-feed guard beside the pattern
    // (FAIR-bioHeaders/FAIR-bioHeaders-Specification#331 at 896341a),
    // reported first.
    for (id, count) in [
        ("fasta-fhr3-schema-other-value", 1),
        ("fasta-fhr3-schema-trailing-newline", 2),
    ] {
        let r = report(id);
        let errors: Vec<_> = r
            .diagnostics
            .iter()
            .filter(|d| d.severity == fair_bioheaders_tools::Severity::Error)
            .collect();
        assert_eq!(errors.len(), count, "{id}: {errors:?}");
        for error in &errors {
            assert_eq!(error.code, "SCHEMA.fhr", "{id}");
            assert_eq!(
                error.location.json_pointer.as_deref(),
                Some("/schema"),
                "{id}: {errors:?}"
            );
        }
        if count == 2 {
            assert_eq!(
                errors[0].message,
                format!("'https://w3id.org/fair-bioheaders/fhr/v1.0.0\\n' {LINE_FEED_GUARD}"),
                "{id}"
            );
        }
    }
}

/// The Python-form message of the v1.0.0 not-line-feed guard, after the
/// failing value's `repr`.
const LINE_FEED_GUARD: &str = r"should not be valid under {'pattern': '\n'}";

/// FAIR-bioHeaders/FAIR-bioHeaders-Specification#331 at 896341a: the
/// `"not": {"pattern": "\n"}` guard beside every `$`-anchored v1.0.0 string
/// pattern. Each trailing-line-feed vector the revision added (and the
/// earlier link one) is rejected at the field's JSON Pointer by the guard,
/// then by the pattern itself (ECMA-262's `$` is the end of the text), with
/// `format: uri` first where the field has it. For an author `uri`, the
/// `agentUri` pair comes before its `nameType`'s `then` pair.
#[test]
fn v100_trailing_line_feed_by_vector() {
    const AGENT: &str = r"'^https://(?:orcid\\.org/[0-9]{4}-[0-9]{4}-[0-9]{4}-[0-9]{3}[0-9X]|ror\\.org/0[0-9a-hjkmnp-tv-z]{6}[0-9]{2})$'";
    const ORCID: &str = r"'^https://orcid\\.org/[0-9]{4}-[0-9]{4}-[0-9]{4}-[0-9]{3}[0-9X]$'";
    const ROR: &str = r"'^https://ror\\.org/0[0-9a-hjkmnp-tv-z]{6}[0-9]{2}$'";
    const TAXON: &str = r"'^(?:(?:https://identifiers\\.org/taxonomy:|https?://purl\\.obolibrary\\.org/obo/NCBITaxon_|https://www\\.ncbi\\.nlm\\.nih\\.gov/Taxonomy/Browser/wwwtax\\.cgi\\?id=|https://www\\.itis\\.gov/servlet/SingleRpt/SingleRpt\\?search_topic=TSN&search_value=)[1-9][0-9]*|https://www\\.ncbi\\.nlm\\.nih\\.gov/datasets/taxonomy/[1-9][0-9]*/)$'";
    const LINK: &str = r#""^(?:(?:[Hh][Tt][Tt][Pp][Ss]?|[Ff][Tt][Pp])://[A-Za-z0-9_~%!$&'\\(\\)*+,;=\\[]|(?:[Uu][Rr][Nn]|[Dd][Oo][Ii]|[Ii][Nn][Ff][Oo]):[!-~])[!-~]*$""#;
    const MASKING: &str = "'^(not-masked|hard-masked|soft-masked|repeat-masked|unknown)$'";
    const IDENTIFIER: &str = r"'^[A-Za-z0-9._\\-]+:[^\\n\\r\\u2028\\u2029]*[^\\t-\\r \\x1c-\\x1f\\x85\\xa0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000\\ufeff][^\\n\\r\\u2028\\u2029]*$'";
    const LINEAGE: &str = r"'^[a-z0-9_]+_odb[0-9]+(\\.[0-9]+)*$'";
    const TOKEN: &str = r"'^[^\\t-\\r \\x1c-\\x1f\\x85\\xa0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000\\ufeff]+$'";
    const ORCID_ID: &str = r"'https://orcid.org/0000-0002-1825-0097\n'";
    const ROR_ID: &str = r"'https://ror.org/000000098\n'";
    const TAXON_ID: &str = r"'https://identifiers.org/taxonomy:9606\n'";
    let pin = &C_V100;
    let Some(root) = corpus::locate(pin) else {
        return;
    };
    let manifest = corpus::manifest(&root, pin);
    let engine = Engine::new().expect("engine");
    assert_eq!(engine.provenance().profile_id, "family-1");
    let vector = |id: &str| -> Json {
        manifest["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("{id} not in the manifest"))
            .clone()
    };
    let errors = |id: &str| -> Vec<(String, Option<String>, String)> {
        let v = vector(id);
        let r = corpus::check_vector(&engine, &root, &v).unwrap_or_else(|e| panic!("{id}: {e}"));
        r.diagnostics
            .iter()
            .filter(|d| d.severity == fair_bioheaders_tools::Severity::Error)
            .map(|d| {
                (
                    d.code.to_string(),
                    d.location.json_pointer.clone(),
                    d.message.clone(),
                )
            })
            .collect()
    };
    let uri = |value: &str| format!("{value} is not a 'uri'");
    let guard = |value: &str| format!("{value} {LINE_FEED_GUARD}");
    let mismatch = |value: &str, pattern: &str| format!("{value} does not match {pattern}");
    // The guard, then the pattern beside it.
    let pair = |value: &str, pattern: &str| [guard(value), mismatch(value, pattern)];
    let author = |value: &str, then: &str| -> Vec<String> {
        let mut messages = vec![uri(value)];
        messages.extend(pair(value, AGENT));
        messages.extend(pair(value, then));
        messages
    };
    let cases: Vec<(&str, &str, &str, Vec<String>)> = vec![
        (
            "fasta-fhr3-masking-trailing-newline",
            "SCHEMA.fhr",
            "/masking",
            pair(r"'not-masked\n'", MASKING).to_vec(),
        ),
        (
            "fasta-fhr3-identifier-trailing-newline",
            "SCHEMA.fhr",
            "/identifier/0",
            pair(r"'doi:10.0000/synthetic\n'", IDENTIFIER).to_vec(),
        ),
        (
            "fasta-fhr3-orcid-trailing-newline",
            "SCHEMA.fhr",
            "/assemblyAuthor/0/uri",
            author(ORCID_ID, ORCID),
        ),
        (
            "fasta-fhr3-ror-trailing-newline",
            "SCHEMA.fhr",
            "/metadataAuthor/0/uri",
            author(ROR_ID, ROR),
        ),
        (
            "fhp-fasta-fhp2-author-uri-trailing-newline",
            "P1.schema",
            "/metadataAuthor/0/uri",
            author(ORCID_ID, ORCID),
        ),
        (
            "fhp-fasta-fhp2-lineage-dataset-trailing-newline",
            "P1.schema",
            "/completeness/lineageDataset",
            pair(r"'primates_odb10\n'", LINEAGE).to_vec(),
        ),
        (
            "fhgff3-fhgff3v2-feature-type-trailing-newline",
            "G2.schema",
            "/featureCounts/0/featureType",
            pair(r"'gene\n'", TOKEN).to_vec(),
        ),
        (
            "fhgff3-fhgff3v2-taxon-uri-trailing-newline",
            "G2.schema",
            "/taxon/uri",
            [vec![uri(TAXON_ID)], pair(TAXON_ID, TAXON).to_vec()].concat(),
        ),
        (
            "fasta-fhr3-link-trailing-newline",
            "SCHEMA.fhr",
            "/relatedLink/0",
            [
                vec![uri(r"'https://example.org/synthetic\n'")],
                pair(r"'https://example.org/synthetic\n'", LINK).to_vec(),
            ]
            .concat(),
        ),
    ];
    let mut wrong = Vec::new();
    for (id, code, pointer, messages) in cases {
        let expected: Vec<(String, Option<String>, String)> = messages
            .into_iter()
            .map(|m| (code.to_owned(), Some(pointer.to_owned()), m))
            .collect();
        let got = errors(id);
        if got != expected {
            wrong.push(format!(
                "{id}:\n  got      {got:?}\n  expected {expected:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// specs/020 P3 (T024): the v1.0.0 non-blank, `minItems` and author `name`
/// rules come from the bundled JSON Schemas under `family-1`. Each C-V100
/// vector for them is rejected by exactly one error at the instance's JSON
/// Pointer, in the engine's jsonschema message form; the valid edge cases
/// (U+200B is text, non-blank list items, author identifiers) pass with no
/// error. The class is `text::is_schema_space`.
#[test]
fn v100_non_blank_by_vector() {
    const CLASS: &str = r"'[^\\t-\\r \\x1c-\\x1f\\x85\\xa0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000\\ufeff]'";
    const IDENTIFIER: &str = r"'^[A-Za-z0-9._\\-]+:[^\\n\\r\\u2028\\u2029]*[^\\t-\\r \\x1c-\\x1f\\x85\\xa0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000\\ufeff][^\\n\\r\\u2028\\u2029]*$'";
    const DOI: &str = r"'^10\\.[0-9]+(\\.[0-9]+)*/[^\\t-\\r \\x1c-\\x1f\\x85\\xa0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000\\ufeff]+$'";
    const TOKEN: &str = r"'^[^\\t-\\r \\x1c-\\x1f\\x85\\xa0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000\\ufeff]+$'";
    const NAME: &str = "'name' is a required property";
    let pin = &C_V100;
    let Some(root) = corpus::locate(pin) else {
        return;
    };
    let manifest = corpus::manifest(&root, pin);
    let engine = Engine::new().expect("engine");
    assert_eq!(engine.provenance().profile_id, "family-1");
    let vector = |id: &str| -> Json {
        manifest["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("{id} not in the manifest"))
            .clone()
    };
    let errors = |id: &str| -> Vec<(String, Option<String>, String)> {
        let v = vector(id);
        let r = corpus::check_vector(&engine, &root, &v).unwrap_or_else(|e| panic!("{id}: {e}"));
        r.diagnostics
            .iter()
            .filter(|d| d.severity == fair_bioheaders_tools::Severity::Error)
            .map(|d| {
                (
                    d.code.to_string(),
                    d.location.json_pointer.clone(),
                    d.message.clone(),
                )
            })
            .collect()
    };
    for id in [
        "fasta-fhr3-non-blank-items",
        "fasta-fhr3-zero-width-space",
        "fasta-fhr3-author-identifiers",
        "fhp-fasta-fhp2-author-identifiers",
    ] {
        assert_eq!(errors(id), vec![], "{id}");
    }
    let blank = |value: &str| format!("{value} does not match {CLASS}");
    let empty = |value: &str| format!("{value} should be non-empty");
    for (id, code, pointer, message) in [
        (
            "fasta-fhr3-blank-genome",
            "SCHEMA.fhr",
            "/genome",
            blank("'   '"),
        ),
        (
            "gfa-fhr3-blank-genome",
            "SCHEMA.fhr",
            "/genome",
            blank("'   '"),
        ),
        (
            "fhp-fasta-fhp2-blank-proteome",
            "P1.schema",
            "/proteome",
            blank("'   '"),
        ),
        (
            "fhgff3-fhgff3v2-blank-annotation",
            "G2.schema",
            "/annotation",
            blank("'   '"),
        ),
        (
            "fasta-fhr3-blank-version",
            "SCHEMA.fhr",
            "/version",
            blank(r"'\u3000'"),
        ),
        (
            "fhp-fasta-fhp2-blank-version",
            "P1.schema",
            "/version",
            blank(r"'\u3000'"),
        ),
        (
            "fhgff3-fhgff3v2-blank-version",
            "G2.schema",
            "/version",
            blank(r"'\u3000'"),
        ),
        // The class edges Rust's `char::is_whitespace` gets wrong or right
        // differently: U+FEFF is space here; U+00A0 and U+0085 too.
        (
            "fasta-fhr3-blank-version-bom",
            "SCHEMA.fhr",
            "/version",
            blank(r"'\ufeff'"),
        ),
        (
            "fasta-fhr3-blank-version-nbsp",
            "SCHEMA.fhr",
            "/version",
            blank(r"'\xa0'"),
        ),
        (
            "fasta-fhr3-blank-version-nel",
            "SCHEMA.fhr",
            "/version",
            blank(r"'\x85'"),
        ),
        (
            "fasta-fhr3-empty-metadata-author",
            "SCHEMA.fhr",
            "/metadataAuthor",
            empty("[]"),
        ),
        (
            "gfa-fhr3-empty-metadata-author",
            "SCHEMA.fhr",
            "/metadataAuthor",
            empty("[]"),
        ),
        (
            "fasta-fhr3-empty-assembly-author",
            "SCHEMA.fhr",
            "/assemblyAuthor",
            empty("[]"),
        ),
        (
            "fhp-fasta-fhp2-empty-metadata-author",
            "P1.schema",
            "/metadataAuthor",
            empty("[]"),
        ),
        (
            "fhgff3-fhgff3v2-empty-metadata-author",
            "G2.schema",
            "/metadataAuthor",
            empty("[]"),
        ),
        (
            "fasta-fhr3-blank-author-name",
            "SCHEMA.fhr",
            "/metadataAuthor/0/name",
            blank("' '"),
        ),
        (
            "fhp-fasta-fhp2-blank-author-name",
            "P1.schema",
            "/metadataAuthor/0/name",
            blank("' '"),
        ),
        (
            "fhgff3-fhgff3v2-blank-author-name",
            "G2.schema",
            "/metadataAuthor/0/name",
            blank("' '"),
        ),
        (
            "fasta-fhr3-taxon-blank-name",
            "SCHEMA.fhr",
            "/taxon/name",
            blank("' '"),
        ),
        (
            "fasta-fhr3-blank-genome-synonym",
            "SCHEMA.fhr",
            "/genomeSynonym/0",
            blank("' '"),
        ),
        (
            "fasta-fhr3-blank-instrument",
            "SCHEMA.fhr",
            "/instrument/0",
            blank(r"'\t'"),
        ),
        (
            "fhp-fasta-fhp2-blank-software-name",
            "P1.schema",
            "/predictionSoftware/0/name",
            blank("' '"),
        ),
        (
            "fhp-fasta-fhp2-blank-source-name",
            "P1.schema",
            "/source/0/name",
            blank("' '"),
        ),
        (
            "fhgff3-fhgff3v2-blank-software-name",
            "G2.schema",
            "/annotationSoftware/0/name",
            blank("' '"),
        ),
        (
            "fhgff3-fhgff3v2-blank-source-name",
            "G2.schema",
            "/source/0/name",
            blank("' '"),
        ),
        // The identifier suffix after the prefix.
        (
            "fasta-fhr3-blank-identifier",
            "SCHEMA.fhr",
            "/identifier/0",
            format!("'doi: ' does not match {IDENTIFIER}"),
        ),
        (
            "fhgff3-fhgff3v2-blank-identifier",
            "G2.schema",
            "/identifier/0",
            format!(r"'ex:\u3000' does not match {IDENTIFIER}"),
        ),
        // FHR `assemblySoftware` is a legacy string or a list of software
        // objects (`anyOf`): as Python `best_match`, the error of the
        // branch whose `type` matches is reported, at its own pointer.
        (
            "fasta-fhr3-blank-legacy-software",
            "SCHEMA.fhr",
            "/assemblySoftware",
            blank("' '"),
        ),
        (
            "fasta-fhr3-blank-software-name",
            "SCHEMA.fhr",
            "/assemblySoftware/0/name",
            blank("' '"),
        ),
        (
            "fasta-fhr3-blank-command-line-option",
            "SCHEMA.fhr",
            "/assemblySoftware/0/commandLineOption/0",
            blank("' '"),
        ),
        // A nameless author (FHR 3.0 authors are closed objects).
        (
            "fasta-fhr3-author-without-name",
            "SCHEMA.fhr",
            "/metadataAuthor/0",
            NAME.to_owned(),
        ),
        (
            "fasta-fhr3-author-without-name-assembly",
            "SCHEMA.fhr",
            "/assemblyAuthor/0",
            NAME.to_owned(),
        ),
        (
            "fhp-fasta-fhp2-author-without-name",
            "P1.schema",
            "/metadataAuthor/0",
            NAME.to_owned(),
        ),
        (
            "fhgff3-fhgff3v2-author-without-name",
            "G2.schema",
            "/metadataAuthor/0",
            NAME.to_owned(),
        ),
        // The class inside anchored patterns.
        (
            "fasta-fhr3-scholarly-article-bom",
            "SCHEMA.fhr",
            "/scholarlyArticle",
            format!(r"'10.1000/synthetic\ufeff' does not match {DOI}"),
        ),
        (
            "fhgff3-fhgff3v2-feature-type-nel",
            "G2.schema",
            "/featureCounts/0/featureType",
            format!(r"'gene\x85' does not match {TOKEN}"),
        ),
    ] {
        assert_eq!(
            errors(id),
            vec![(code.to_owned(), Some(pointer.to_owned()), message)],
            "{id}"
        );
    }
    // An empty list item fails `minLength` and the class: jsonschema reports
    // both keywords, `minLength` first (the engine's best-match order).
    let both = errors("fhp-fasta-fhp2-blank-command-line-option");
    let pointer = Some("/predictionSoftware/0/commandLineOption/0".to_owned());
    assert_eq!(
        both,
        vec![
            ("P1.schema".to_owned(), pointer.clone(), empty("''")),
            ("P1.schema".to_owned(), pointer, blank("''")),
        ]
    );
    // The microdata vector (outside `check_vector`): the engine's microdata
    // export under `family-1` refuses the empty author list the same way.
    let html = std::fs::read_to_string(
        root.join("conformance").join(
            vector("microdata-fhr3-empty-author")["file"]
                .as_str()
                .unwrap(),
        ),
    )
    .unwrap();
    let refused = engine
        .microdata_export_family(
            &html,
            fair_bioheaders_tools::microdata::Family::Fhr,
            fair_bioheaders_tools::ExportFormat::MetadataYaml,
            &fair_bioheaders_tools::microdata::Limits::default(),
        )
        .map(|_| ())
        .unwrap_err();
    let fair_bioheaders_tools::ExportError::Metadata(
        fair_bioheaders_tools::CombineError::Rejected(d),
    ) = refused
    else {
        panic!("{refused}");
    };
    assert_eq!(
        (
            d.code.to_string(),
            d.location.json_pointer.as_deref(),
            d.message.as_str()
        ),
        (
            "SCHEMA.fhr".to_owned(),
            Some("/metadataAuthor"),
            "[] should be non-empty"
        )
    );
}
