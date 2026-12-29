// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Wasm JSON shapes against the other bindings (review finding 9).
//!
//! The parity cases compare the module with a native build of the same
//! `api.rs`, so they cannot see `api.rs` drifting from the PyO3 dicts or the
//! C accessors. This test pins the key set of every JSON object the Wasm
//! interface returns against the keys the PyO3 binding sets (read from
//! `fair-bioheaders-tools-python/src/lib.rs`) and the fields the C ABI
//! exposes (the `FH_SEL_*`, `FH_CK_*`, `FH_PROV_*` and `FH_DIAG_*`
//! constants in `fair-bioheaders-tools-capi/src/`). A key added to,
//! renamed in or dropped from one binding fails here until the others (or
//! the documented differences below) follow.
//!
//! Documented shape differences (contracts/wasm-interface.md):
//! - `layers`: Wasm objects `{layer, status, not_run_reason}`; PyO3 tuples
//!   `(layer, status, not_run_reason)`; C `fh_result_layer_status`.
//! - `provenance.limits_applied`: Wasm `{kind: {value, raised}}`; PyO3
//!   `{kind: (value, raised)}`; C (`FH_PROV_LIMITS_APPLIED`) a JSON array of
//!   `{kind, value, raised}`.
//! - strip: the PyO3 dict carries `payload`; Wasm returns the payload as the
//!   result's binary data instead.
//! - combine and convert: the PyO3 dict carries `output`; Wasm returns the
//!   output as the result's binary data instead.
//! - migrate (specs/020 T063): the output is the result's binary data (PyO3
//!   `output`); the C ABI document is the same value with `camelCase` keys.
//! - parent links: the reports in the document (`parents[].report`,
//!   `target`) are this interface's reports, as above.

#[path = "../../fair-bioheaders-tools/tests/corpus/mod.rs"]
mod corpus;

use data_encoding::BASE64;
use fhcore_wasm::api::{self, Genome};
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

type Keys = BTreeSet<String>;

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn source(rel: &str) -> String {
    std::fs::read_to_string(crates().join(rel)).unwrap()
}

/// The C ABI's source: every file of its `src/`.
fn capi_source() -> String {
    let mut files: Vec<_> = std::fs::read_dir(crates().join("fair-bioheaders-tools-capi/src"))
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    files
        .iter()
        .map(|file| std::fs::read_to_string(file).unwrap())
        .collect()
}

/// The body of `fn name` in `src` (up to the next top-level item).
fn body<'a>(src: &'a str, name: &str) -> &'a str {
    let start = src
        .find(&format!("\nfn {name}<"))
        .unwrap_or_else(|| panic!("PyO3: fn {name} not found"));
    let rest = &src[start + 1..];
    let end = rest[1..].find("\nfn ").map_or(rest.len(), |e| e + 1);
    &rest[..end]
}

/// The literal keys `var.set_item("key", ...)` (or
/// `var.set_item(intern!(py, "key"), ...)`) sets in `body`, by `var`.
fn set_items(body: &str) -> BTreeMap<String, Keys> {
    let body = &body.replace(".set_item(intern!(py, \"", ".set_item(\"");
    let mut out: BTreeMap<String, Keys> = BTreeMap::new();
    let pattern = ".set_item(\"";
    let mut from = 0;
    while let Some(i) = body[from..].find(pattern) {
        let at = from + i;
        let var: String = body[..at]
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let key_start = at + pattern.len();
        let key_end = key_start + body[key_start..].find('"').unwrap();
        out.entry(var)
            .or_default()
            .insert(body[key_start..key_end].to_owned());
        from = key_end;
    }
    out
}

/// The keys of every object in `v`, by path (array elements as `[]`).
fn collect(v: &Json, path: &str, out: &mut BTreeMap<String, Keys>) {
    match v {
        Json::Object(map) => {
            let keys = out.entry(path.to_owned()).or_default();
            keys.extend(map.keys().cloned());
            for (k, child) in map {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                collect(child, &p, out);
            }
        }
        Json::Array(items) => {
            for item in items {
                collect(item, &format!("{path}[]"), out);
            }
        }
        _ => {}
    }
}

/// `src` with the whitespace after each `.set_item(` removed, so a key on the
/// next line is read too.
fn collapse_calls(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find(".set_item(") {
        let end = i + ".set_item(".len();
        out.push_str(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    out.push_str(rest);
    out
}

fn keys(list: &[&str]) -> Keys {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn union<'a>(sets: impl IntoIterator<Item = &'a Keys>) -> Keys {
    sets.into_iter().flatten().cloned().collect()
}

/// PyO3's `fn name` builds its dict from the shared document `document`
/// (`binding::document`, spec 021), as `api.rs` builds its text: one key set,
/// so there are no keys to compare but `sets`, those PyO3 sets again on it.
fn assert_shared(py: &str, name: &str, document: &str, sets: &[&str]) {
    let body = body(py, name);
    for part in [document, "dict_of(py, &"] {
        assert!(body.contains(part), "PyO3 {name}: no `{part}`");
    }
    let own: Keys = set_items(body).into_values().flatten().collect();
    assert_eq!(own, keys(sets), "PyO3 {name}: keys set beside the document");
    assert_eq!(
        body.matches("set_item(").count(),
        sets.len(),
        "PyO3 {name}: a key that is not a literal"
    );
    let name = document.split(['(', ':']).next().unwrap();
    let wasm = source("fair-bioheaders-tools-wasm/src/api.rs");
    assert!(wasm.contains(name), "Wasm: no `{name}`");
}

#[test]
fn json_keys_match_the_pyo3_dicts_and_the_c_accessors() {
    let py = collapse_calls(&source("fair-bioheaders-tools-python/src/lib.rs"));
    let capi = capi_source();
    let engine = api::engine_new(b"").unwrap();

    // --- reports: a valid file (selection, checksum) and an invalid one
    // (diagnostics), verified.
    let mut report = BTreeMap::new();
    let Some(spec) = corpus::locate(&corpus::C_SOURCE) else {
        return;
    };
    for rel in [
        "conformance/valid/fasta-lf.fhr.fasta",
        "conformance/valid/fhgff3-crlf.fhgff3.gff3",
    ] {
        let bytes = std::fs::read(spec.join(rel)).unwrap();
        let json: Json =
            serde_json::from_str(&api::verify_bytes(&engine, 1, 0, &bytes).unwrap()).unwrap();
        collect(&json, "", &mut report);
    }
    let invalid = b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.4.0\n>s\nACGT\n";
    let json: Json =
        serde_json::from_str(&api::verify_bytes(&engine, 1, 0, invalid).unwrap()).unwrap();
    collect(&json, "", &mut report);
    for path in ["selection", "checksum", "diagnostics[]", "provenance"] {
        assert!(report.contains_key(path), "no {path} in the sample reports");
    }

    let py_report = set_items(body(&py, "report_to_py"));
    assert_eq!(
        report[""], py_report["out"],
        "report keys vs PyO3 report_to_py"
    );
    assert_eq!(
        union([&report["selection"], &report["checksum"]]),
        py_report["item"],
        "selection and checksum keys vs PyO3 report_to_py"
    );
    assert_shared(&py, "diagnostic_to_py", "DiagnosticDocument(d)", &[]);
    let diagnostic = report["diagnostics[]"].clone();
    let py_prov = set_items(body(&py, "provenance_to_py"));
    assert_eq!(
        report["provenance"], py_prov["item"],
        "provenance keys vs PyO3"
    );
    // limits_applied: one entry per limit kind, each {value, raised}.
    let limit_entry = union(
        report
            .iter()
            .filter(|(p, _)| p.starts_with("provenance.limits_applied."))
            .map(|(_, k)| k),
    );
    assert_eq!(
        limit_entry,
        keys(&["value", "raised"]),
        "limits_applied entries"
    );
    assert_eq!(
        report["layers[]"],
        keys(&["layer", "status", "not_run_reason"]),
        "layer objects (PyO3: the same three as a tuple)"
    );

    // --- the C accessors: every field constant names a Wasm key.
    let c_fields = |prefix: &str| -> Vec<String> {
        capi.lines()
            .filter_map(|l| l.strip_prefix(&format!("pub const {prefix}")))
            .map(|rest| rest.split(':').next().unwrap().to_ascii_lowercase())
            .collect()
    };
    let check_c = |prefix: &str, wasm: &Keys, renames: &[(&str, &str)], absent: &[&str]| {
        let fields = c_fields(prefix);
        assert!(!fields.is_empty(), "no {prefix} constants");
        for field in fields {
            if absent.contains(&field.as_str()) {
                continue;
            }
            let key = renames
                .iter()
                .find(|(c, _)| *c == field)
                .map_or(field.as_str(), |(_, k)| k);
            assert!(
                wasm.contains(key),
                "C {prefix}{field} has no Wasm key {key}"
            );
        }
    };
    check_c("FH_SEL_", &report["selection"], &[], &[]);
    check_c("FH_CK_", &report["checksum"], &[], &[]);
    check_c("FH_PROV_", &report["provenance"], &[], &[]);
    // FH_DIAG_PARENT_INDEX is a parent-link diagnostic's field, not a report's.
    check_c(
        "FH_DIAG_",
        &report["diagnostics[]"],
        &[("line", "header_line")],
        &["parent_index"],
    );

    // --- strip: the PyO3 dict without its payload.
    let mut strip = BTreeMap::new();
    let fasta = std::fs::read(spec.join("conformance/valid/fasta-lf.fhr.fasta")).unwrap();
    for (c, input) in [
        (1, fasta.as_slice()),
        (1, b";~a: b\n>s\nA\n;~late: x\n".as_slice()),
    ] {
        let (json, _) = api::strip_bytes(&engine, c, input).unwrap();
        collect(&serde_json::from_str(&json).unwrap(), "", &mut strip);
        // The strip stream's finish document has the same keys.
        let mut stream = api::strip_stream_new(&engine, c).unwrap();
        api::strip_stream_feed(&mut stream, input).unwrap();
        let (json, _) = api::strip_stream_finish(stream).unwrap();
        collect(&serde_json::from_str(&json).unwrap(), "", &mut strip);
    }
    let mut py_strip = set_items(body(&py, "strip_to_py")).remove("out").unwrap();
    py_strip.remove("payload");
    assert_eq!(
        strip[""], py_strip,
        "strip keys vs PyO3 strip_to_py (less payload)"
    );

    // --- header reports: every embedded entry of the parity manifest, so
    // the report, raised and limit statuses and reference raises all occur.
    let manifest: Json = serde_json::from_slice(
        &std::fs::read(
            crates().join("fair-bioheaders-tools/tests/corpus/gff3-header-report-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let label = manifest["reference"]["target_label"].as_str().unwrap();
    let mut hr = BTreeMap::new();
    let mut statuses = BTreeSet::new();
    for entry in manifest["entries"].as_array().unwrap() {
        if entry["embedded"].as_bool() != Some(true) {
            continue;
        }
        let digest = entry["target_sha256"].as_str().unwrap();
        let target = BASE64
            .decode(manifest["files"][digest].as_str().unwrap().as_bytes())
            .unwrap();
        let genome_bytes = entry["genome"].as_str().map(|g| {
            BASE64
                .decode(manifest["genomes"][g].as_str().unwrap().as_bytes())
                .unwrap()
        });
        let genome = entry["genome"].as_str().map(|g| Genome {
            label: g,
            container: api::container_for_name(g),
            bytes: genome_bytes.as_deref().unwrap(),
        });
        let json: Json =
            serde_json::from_str(&api::header_report(&engine, label, &target, genome).unwrap())
                .unwrap();
        statuses.insert(json["status"].as_str().unwrap().to_owned());
        collect(&json, "", &mut hr);
    }
    assert!(
        statuses.contains("report") && statuses.contains("raised"),
        "{statuses:?}"
    );
    assert_shared(
        &py,
        "header_report_to_py",
        "HeaderReportDocument::new(&result)",
        &[],
    );
    // The five checks and the two kinds of raise have the keys of the results
    // PyO3 still builds itself.
    let checks = ["placement", "yaml", "checksum", "schema", "genome_link"];
    for check in checks {
        assert!(hr["report"].contains(check), "header report check {check}");
    }
    let raised = set_items(body(&py, "raised_to_py"));
    let wasm_raised = union(
        ["raised", "reference_raises"]
            .iter()
            .filter_map(|p| hr.get(*p)),
    );
    assert_eq!(wasm_raised, raised["raised"], "raised keys vs PyO3");

    // --- SeqCol and vitalStats: computed, rejected and data-error documents
    // (whole and chunked, the chunked vitalStats of interface 0.8 whole and
    // byte by byte), against the PyO3 dicts.
    let fasta_inputs: [&[u8]; 3] = [
        fasta.as_slice(),
        b";~a: b\n>s\nA\n;~late: x\n",
        b">s\nAC\xff\n",
    ];
    let mut seqcol = BTreeMap::new();
    let mut seqcol_statuses = BTreeSet::new();
    let mut stats = BTreeMap::new();
    let mut stats_statuses = BTreeSet::new();
    for input in fasta_inputs.into_iter().chain([b"\n>s\n\n".as_slice()]) {
        let json: Json = serde_json::from_str(&api::seqcol_bytes(&engine, input).unwrap()).unwrap();
        seqcol_statuses.insert(json["status"].as_str().unwrap().to_owned());
        collect(&json, "", &mut seqcol);
        let mut stream = api::seqcol_stream_new(&engine).unwrap();
        api::seqcol_stream_feed(&mut stream, input).unwrap();
        let streamed: Json =
            serde_json::from_str(&api::seqcol_stream_finish(stream).unwrap()).unwrap();
        assert_eq!(streamed, json, "chunked SeqCol");
        let text = api::vital_stats_bytes(&engine, input).unwrap();
        for chunk in [input.len().max(1), 1] {
            let mut stream = api::vital_stats_stream_new(&engine).unwrap();
            for piece in input.chunks(chunk) {
                let progress: Json = serde_json::from_str(
                    &api::vital_stats_stream_feed(&mut stream, piece).unwrap(),
                )
                .unwrap();
                assert!(
                    ["need-more", "complete"].contains(&progress["progress"].as_str().unwrap()),
                    "{progress}"
                );
                assert_eq!(progress.as_object().unwrap().len(), 1, "{progress}");
            }
            assert_eq!(
                api::vital_stats_stream_finish(stream).unwrap(),
                text,
                "chunked vitalStats"
            );
        }
        let json: Json = serde_json::from_str(&text).unwrap();
        stats_statuses.insert(json["status"].as_str().unwrap().to_owned());
        collect(&json, "", &mut stats);
    }
    assert_eq!(
        seqcol_statuses,
        keys(&["computed", "rejected", "not-utf8"]),
        "SeqCol statuses"
    );
    assert_eq!(
        stats_statuses,
        keys(&["computed", "rejected", "no-stats"]),
        "vitalStats statuses"
    );
    let py_seqcol = set_items(body(&py, "seqcol_to_py"));
    assert_eq!(
        seqcol[""], py_seqcol["out"],
        "SeqCol keys vs PyO3 seqcol_to_py"
    );
    assert_eq!(
        seqcol["level1"], py_seqcol["l1"],
        "SeqCol level1 keys vs PyO3"
    );
    assert_shared(&py, "stats_to_py", "VitalStatsDocument::new(&result)", &[]);

    // --- combine and convert: written (with and without a checksum) and
    // rejected documents, against the PyO3 dicts less `output` and the C
    // accessors (`FH_WRITTEN_*` text fields, `fh_written_output_bytes`).
    let mut written = BTreeMap::new();
    let mut written_statuses = BTreeSet::new();
    let late = b";~a: b\n>s\nA\n;~late: x\n".as_slice();
    for (json, data) in [
        api::combine_bytes(&engine, 1, &fasta, 1, &fasta).unwrap(),
        api::combine_bytes(&engine, 1, &fasta, 1, late).unwrap(),
        api::convert_bytes(&engine, 1, &fasta, 5).unwrap(),
        api::convert_bytes(&engine, 5, b"- a\n", 6).unwrap(),
    ] {
        let json: Json = serde_json::from_str(&json).unwrap();
        assert_eq!(
            json["output_bytes"],
            data.len(),
            "output_bytes is the data's length"
        );
        written_statuses.insert(json["status"].as_str().unwrap().to_owned());
        collect(&json, "", &mut written);
    }
    assert_eq!(
        written_statuses,
        keys(&["written", "rejected"]),
        "combine/convert statuses"
    );
    for name in ["written_to_py", "rejected_to_py"] {
        let mut py_written = set_items(body(&py, name)).remove("out").unwrap();
        assert!(py_written.remove("output"), "PyO3 {name} sets output");
        assert_eq!(
            written[""], py_written,
            "combine/convert keys vs PyO3 {name} (less output)"
        );
    }
    assert_eq!(
        written["diagnostic"], diagnostic,
        "combine/convert diagnostic keys vs PyO3"
    );
    // FH_WRITTEN_OK and FH_WRITTEN_REJECTED are the status values.
    check_c("FH_WRITTEN_", &written[""], &[], &["ok", "rejected"]);
    assert!(
        capi.contains("pub unsafe extern \"C\" fn fh_written_output_bytes("),
        "C fh_written_output_bytes"
    );

    // --- parent links: every status, verdict, reason, disposition and
    // reference view, against PyO3 `parentlinks_to_py` and
    // `reference_to_py` and the C ABI's constants.
    let digest = {
        let r: Json =
            serde_json::from_str(&api::verify_bytes(&engine, 1, 1, &fasta).unwrap()).unwrap();
        r["checksum"]["computed"].as_str().unwrap().to_owned()
    };
    let target = |claims: &[(&str, Option<&str>)]| {
        let mut t =
            String::from(";~schema: https://w3id.org/fair-bioheaders/fht/v0.7.0\n;~derivedFrom:\n");
        for (header_type, checksum) in claims {
            t.push_str(&format!(";~- headerType: {header_type}\n"));
            if let Some(c) = checksum {
                t.push_str(&format!(";~  checksum: {c}\n"));
            }
            t.push_str(";~  relationship: derivedFrom\n");
        }
        t.push_str(">s\nACGT\n");
        t.into_bytes()
    };
    let head = String::from_utf8_lossy(&fasta).into_owned();
    let inf = format!(";~x-junk: .inf\n{head}").into_bytes();
    let raises = format!(";~a: b: c\n{head}").into_bytes();
    let wide = format!(";~x-junk: {}\n{head}", "a".repeat(600)).into_bytes();
    let tiny = b">s\nA\n".to_vec();
    let parent = |label: &'static str, container: i32, bytes: &'static [u8]| api::Parent {
        label: label.as_bytes(),
        container,
        bytes,
    };
    let leak = |b: Vec<u8>| -> &'static [u8] { Box::leak(b.into_boxed_slice()) };
    let (fasta_s, inf_s, raises_s, wide_s, tiny_s) = (
        leak(fasta.clone()),
        leak(inf),
        leak(raises),
        leak(wide),
        leak(tiny),
    );
    let narrow = api::engine_new(br#"{"limits":{"header_bytes":512}}"#).unwrap();
    let mut pl = BTreeMap::new();
    let mut values: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (e, t, parents, flags) in [
        (
            &engine,
            target(&[("FHR", Some(&digest))]),
            vec![parent("a.fa", 1, fasta_s)],
            0,
        ),
        (
            &engine,
            target(&[("FHR", Some("AAAA")), ("FHT", Some("BBBB")), ("FHR", None)]),
            vec![
                parent("a.fa", 1, fasta_s),
                parent("tiny.fa", 1, tiny_s),
                parent("inf.fa", 1, inf_s),
                parent("raises.fa", 1, raises_s),
                parent("meta.yaml", 5, fasta_s),
            ],
            0,
        ),
        (
            &engine,
            target(&[("FHT", Some("BBBB"))]),
            vec![parent("a.fa", 1, fasta_s)],
            1,
        ),
        (&narrow, target(&[]), vec![parent("wide.fa", 1, wide_s)], 0),
    ] {
        let doc: Json = serde_json::from_str(
            &api::verify_parent_links(e, 0, &t, parents.as_slice(), flags).unwrap(),
        )
        .unwrap();
        collect(&doc, "", &mut pl);
        let mut note = |what: &'static str, v: &Json| {
            if let Some(s) = v.as_str() {
                values.entry(what).or_default().insert(s.to_owned());
            }
        };
        note("status", &doc["status"]);
        for c in doc["claims"].as_array().unwrap() {
            note("verdict", &c["verdict"]);
            note("reason", &c["reason"]);
        }
        for p in doc["parents"].as_array().unwrap() {
            note("disposition", &p["disposition"]);
            note("reference", &p["reference"]["status"]);
        }
    }
    // Some of its `set_item(` calls put the key on the next line.
    let py_pl = set_items(&collapse_calls(body(&py, "parentlinks_to_py")));
    assert_eq!(
        pl[""], py_pl["out"],
        "parent-link keys vs PyO3 parentlinks_to_py"
    );
    // PyO3 builds claims and parent rows each as `item`, and adds `parent`
    // to each diagnostic `item`.
    assert_eq!(
        union([&pl["claims[]"], &pl["parents[]"], &keys(&["parent"])]),
        py_pl["item"],
        "claim and parent-row keys vs PyO3"
    );
    assert_eq!(
        pl["diagnostics[]"],
        union([&diagnostic, &keys(&["parent"])]),
        "parent-link diagnostic keys vs PyO3"
    );
    assert_eq!(
        pl["parents[].report"], report[""],
        "parent reports are this interface's reports"
    );
    assert_eq!(pl["target"], report[""], "the target's report");
    let py_ref = set_items(body(&py, "reference_to_py"));
    assert_eq!(
        pl["parents[].reference"], py_ref["out"],
        "reference view keys vs PyO3 reference_to_py"
    );
    assert_eq!(pl["parents[].reference.diagnostic"], diagnostic);
    // Every C value constant is a value seen (lower case, `_` as `-`), and
    // every C text field a key.
    let seen = |what: &str, prefix: &str, skip: &[&str]| {
        for field in c_fields(prefix) {
            if skip.contains(&field.as_str()) {
                continue;
            }
            let value = field.replace('_', "-");
            assert!(
                values[what].contains(&value),
                "C {prefix}{field}: no {what} {value} in {:?}",
                values[what]
            );
        }
    };
    seen("status", "FH_PL_", &["require_all"]);
    seen(
        "verdict",
        "FH_CLAIM_",
        &["header_type", "checksum", "relationship"],
    );
    seen("reason", "FH_NC_", &[]);
    seen(
        "disposition",
        "FH_PARENT_",
        &[
            "code",
            "message",
            "reference_read",
            "reference_unread",
            "reference_raised",
            "reference_limit",
        ],
    );
    for field in c_fields("FH_PARENT_REFERENCE_") {
        assert!(
            values["reference"].contains(&field),
            "C FH_PARENT_REFERENCE_{field}"
        );
    }
    check_c(
        "FH_CLAIM_",
        &pl["claims[]"],
        &[],
        &["checked_pass", "checked_fail", "not_checked"],
    );
    check_c(
        "FH_PARENT_",
        &pl["parents[]"],
        &[],
        &[
            "recorded_match",
            "not_recorded",
            "unchecked",
            "compared_no_match",
            "reference_read",
            "reference_unread",
            "reference_raised",
            "reference_limit",
        ],
    );
}

/// A synthetic FHGFF3 carrier of one model record, a revision of
/// `previous` when given, with its checksum restamped by the engine.
fn fhgm_carrier(engine: &fair_bioheaders_tools::Engine, previous: Option<&[u8]>) -> Vec<u8> {
    let genome =
        r#"{"accession":"SYNTHETIC_ASSEMBLY.1","seqcol_id":"J3Hvvqu0USaOuxA-3wRFyZ3YPdnSEDCp"}"#;
    let prev = previous.map(|p| {
        String::from_utf8_lossy(p)
            .lines()
            .find_map(|l| l.strip_prefix("#~checksum: ").map(str::to_owned))
            .unwrap()
    });
    let version = if prev.is_some() { 2 } else { 1 };
    let pred = prev.map_or(String::new(), |c| {
        format!(
            r#","predecessor":{{"annotationChecksum":"{c}","modelId":"m0","modelVersion":"1"}}"#
        )
    });
    let text = format!(
        "##gff-version 3\n#~schema: \"https://w3id.org/fair-bioheaders/fhgff3/v0.5.0\"\n\
         #~schemaVersion: \"1.1\"\n#~annotation: \"Synthetic\"\n#~taxon: {{\"name\":\"Synthetic example\"}}\n\
         #~metadataAuthor: [{{\"name\":\"Example curator\"}}]\n#~dateCreated: \"2026-11-10\"\n\
         #~genomeReference: {genome}\n#~version: \"{version}\"\n\
         #~x-fhgm-models: [{{\"featureId\":\"g0\",\"modelId\":\"m0\",\"modelVersion\":\"{version}\"{pred},\
         \"reference\":{{\"genomeReference\":{genome}}}}}]\n#~checksum: CHECKSUM\n\
         chr1\tsynthetic\tgene\t1\t9\t.\t+\t.\tID=g0\n"
    );
    let report: Json =
        serde_json::from_str(&api::verify_bytes(engine, 1, 4, text.as_bytes()).unwrap()).unwrap();
    text.replace("CHECKSUM", report["checksum"]["computed"].as_str().unwrap())
        .into_bytes()
}

#[test]
fn fhgm_keys_match_pyo3_fhgm_to_py_and_the_c_constants() {
    // Spec 017 T013d: the FHGM document's keys against PyO3 `fhgm_to_py`
    // (the shared document) and `raised_to_py`, and every `FH_FHGM_*` constant of
    // the C ABI against a value or key the document has.
    let py = collapse_calls(&source("fair-bioheaders-tools-python/src/lib.rs"));
    let capi = capi_source();
    let engine = api::engine_new(b"").unwrap();
    let narrow = api::engine_new(br#"{"limits":{"header_lines":3}}"#).unwrap();
    let c1 = fhgm_carrier(&engine, None);
    let c2 = fhgm_carrier(&engine, Some(&c1));
    // The body edited after its checksum was computed.
    let stale = String::from_utf8_lossy(&c1)
        .replace("\t1\t9\t", "\t1\t8\t")
        .into_bytes();
    let raising = b"##gff-version 3\n#~y: \xff\n".to_vec();
    let b1 = b"##gff-version 3\n#~a: b: c\n".to_vec();
    let none: [&[u8]; 0] = [];
    let one: [&[u8]; 1] = [&c1];
    let mut doc_keys = BTreeMap::new();
    let mut values: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (e, data, preds, contract, flags) in [
        (&engine, &c2, &one[..], api::FHGM_NATIVE, api::FHGM_ENABLED),
        (&engine, &c2, &none[..], api::FHGM_NATIVE, api::FHGM_ENABLED),
        (&engine, &c2, &one[..], api::FHGM_DRAFT, api::FHGM_ENABLED),
        (&engine, &c2, &one[..], api::FHGM_NATIVE, 0),
        (
            &engine,
            &stale,
            &none[..],
            api::FHGM_NATIVE,
            api::FHGM_ENABLED,
        ),
        (
            &engine,
            &raising,
            &none[..],
            api::FHGM_NATIVE,
            api::FHGM_ENABLED,
        ),
        (&engine, &b1, &none[..], api::FHGM_NATIVE, api::FHGM_ENABLED),
        (&narrow, &c2, &one[..], api::FHGM_NATIVE, api::FHGM_ENABLED),
    ] {
        let doc: Json =
            serde_json::from_str(&api::fhgm_check_models(e, data, preds, contract, flags).unwrap())
                .unwrap();
        collect(&doc, "", &mut doc_keys);
        let mut note = |what: &'static str, v: &Json| {
            if let Some(s) = v.as_str() {
                values.entry(what).or_default().insert(s.to_owned());
            }
        };
        note("status", &doc["status"]);
        let r = &doc["report"];
        for layer in ["model", "header", "feature"] {
            note("verdict", &r[layer]);
        }
        note("checksum", &r["checksum"]);
    }
    for (what, want) in [
        ("status", &["report", "lane", "raised", "limit"][..]),
        ("verdict", &["pass", "reject", "not-run"]),
        ("checksum", &["verify", "stale", "not-run"]),
    ] {
        assert_eq!(values[what], keys(want), "{what} values seen");
    }

    assert_shared(
        &py,
        "fhgm_to_py",
        "FhgmDocument::new(result.as_ref())",
        &["contract"],
    );
    assert_eq!(
        doc_keys["report.rules"],
        keys(&["K1", "K2", "K3", "K4", "K5", "K6"])
    );
    assert_eq!(
        doc_keys["report.snapshots[].rules.K6"], doc_keys["report.rules.K1"],
        "a snapshot's rules are the report's"
    );
    let raised = set_items(body(&py, "raised_to_py"));
    assert_eq!(doc_keys["raised"], raised["raised"], "raised keys vs PyO3");
    // The one difference in shape: the contract is the object the C ABI's
    // FH_FHGM_CONTRACT text holds as compact JSON, not that text.
    assert!(doc_keys.contains_key("report.contract"));

    // Every FH_FHGM_* constant: a status, a layer value, a layer (a report
    // key), a text field (a report key; TEXT is `lines`), a pointer field,
    // or a call argument (these numbers are the api module's).
    let mut classified = 0;
    for line in capi.lines() {
        let Some(rest) = line.strip_prefix("pub const FH_FHGM_") else {
            continue;
        };
        let (name, value) = rest.split_once(':').unwrap();
        let value: i64 = value
            .split('=')
            .nth(1)
            .unwrap()
            .trim()
            .trim_end_matches(';')
            .parse()
            .unwrap();
        let field = name.to_ascii_lowercase();
        let dashed = field.replace('_', "-");
        classified += 1;
        match name {
            "ENABLED" => assert_eq!(value, i64::from(api::FHGM_ENABLED)),
            "NATIVE" => assert_eq!(value, i64::from(api::FHGM_NATIVE)),
            "DRAFT" => assert_eq!(value, i64::from(api::FHGM_DRAFT)),
            "CARRIER" => {}
            "REPORT" | "LANE" | "RAISED" | "LIMIT" => {
                assert!(values["status"].contains(&field), "C FH_FHGM_{name}");
            }
            "PASS" | "REJECT" | "NOT_RUN" => {
                assert!(values["verdict"].contains(&dashed), "C FH_FHGM_{name}");
            }
            "VERIFY" | "STALE" => assert!(values["checksum"].contains(&field)),
            "CHECKSUM_NOT_RUN" => assert!(values["checksum"].contains("not-run")),
            "TEXT" => assert!(doc_keys["report"].contains("lines")),
            _ => match field.strip_prefix("pointer_") {
                Some(p) => {
                    let key = if p == "model_id" { "modelId" } else { p };
                    assert!(
                        doc_keys["report.pointers[]"].contains(key),
                        "C FH_FHGM_{name}"
                    );
                }
                None => assert!(
                    doc_keys["report"].contains(&field),
                    "C FH_FHGM_{name} has no report key {field}"
                ),
            },
        }
    }
    assert_eq!(classified, 30, "FH_FHGM_* constants");
}

#[test]
fn migrate_documents_and_ledgers_are_the_engines_on_every_binding() {
    // specs/020 T063 (SC-004, contracts/migrate.md M14.4). The Wasm document
    // is `Migration::to_json`'s bytes and its output the engine's, for the
    // parity set; a usage error's document is `MigrateError::to_json_value`;
    // the ledger is `Ledger::rewrite_json`'s bytes. PyO3 and the C ABI build
    // theirs from the same walkers (read from their sources below; the C ABI
    // with `KeyStyle::Camel`), so the documents are equal modulo key
    // style and the ledger byte-identical on every surface. This crate
    // cannot link PyO3 or the C ABI, so they are compared through their
    // sources; a runtime comparison of all three is a follow-up.
    // The source-substring asserts below are a stopgap until T063's runtime
    // comparison: they catch a binding that stops calling the engine's
    // builders, not one that changes what it does with their values.
    use fair_bioheaders_tools::Container;
    use fair_bioheaders_tools::migrate::{Ledger, LedgerEntry, MigrateOptions};

    let py = source("fair-bioheaders-tools-python/src/migrate.rs");
    let capi = capi_source();
    let wasm = source("fair-bioheaders-tools-wasm/src/api.rs");
    for (binding, src, calls) in [
        (
            "PyO3",
            &py,
            &[
                "document_to_py(py, &MigrationDocument::new(m, engine), exact_decimals)",
                "write(&MigrationDocument::new(m, engine), KeyStyle::Snake)",
                ".document(engine)",
                "write_file(&merged.rewrite()?)",
            ][..],
        ),
        (
            "C ABI",
            &capi,
            &[
                "write_for_nul(&MigrationDocument::new(m, engine), KeyStyle::Camel)",
                ".document(engine)",
                "write_file_for_nul(&ledger.rewrite()",
            ][..],
        ),
        (
            "Wasm",
            &wasm,
            &[
                "MigrationDocument::new(m, engine)",
                "ErrorDocument::new(&error, engine)",
                "layer::calls::ledger_merge(engine, ",
            ][..],
        ),
    ] {
        for call in calls {
            assert!(src.contains(call), "{binding}: no `{call}`");
        }
    }

    let Some(root) = corpus::locate(&corpus::C_SOURCE) else {
        assert!(
            std::env::var_os("FH_REQUIRE_CORPUS").is_none(),
            "FH_REQUIRE_CORPUS: the C-SOURCE corpus is missing"
        );
        return;
    };
    let read = |rel: &str| std::fs::read(root.join("conformance").join(rel)).unwrap();
    let engine = api::engine_new(b"").unwrap();
    let base = read("valid/fasta-lf.fhr.fasta");
    let mut tampered = base.clone();
    let last = tampered.len() - 2;
    tampered[last] = if tampered[last] == b'A' { b'C' } else { b'A' };
    let migrated = engine
        .migrate_bytes(Container::Fasta, &base, &MigrateOptions::default())
        .unwrap()
        .output
        .unwrap();
    let parent_new = format!("{}A=", "B".repeat(42));
    let ledger_doc = format!(
        r#"{{"ledger_version":"1.0","entries":[{{"file":"genome.fhr.fa","header_type":"FHR","old":"{}=","new":"{parent_new}"}}]}}"#,
        "A".repeat(43)
    );
    let with_ledger = serde_json::json!({
        "ledger": [{"source": "ledger.json", "document": ledger_doc}],
        "label": "annotation.gff3",
    })
    .to_string();
    let set: [(&str, i32, Container, Vec<u8>, String); 6] = [
        ("migrated", 1, Container::Fasta, base.clone(), String::new()),
        (
            "markers",
            1,
            Container::Fasta,
            read("valid/fasta-raw-record-markers.fhr.fasta"),
            String::new(),
        ),
        (
            "needs-input",
            1,
            Container::Fasta,
            base.clone(),
            r#"{"edits":[{"op":"remove","path":"/taxon/uri"}]}"#.to_owned(),
        ),
        ("refused", 1, Container::Fasta, tampered, String::new()),
        ("unchanged", 1, Container::Fasta, migrated, String::new()),
        (
            "gff3-ledger",
            4,
            Container::Gff3,
            read("valid/fhgff3-crlf-canonical-parent.fhgff3.gff3"),
            with_ledger,
        ),
    ];
    let mut statuses = BTreeSet::new();
    for (what, c, container, input, options) in &set {
        let opts = if options.is_empty() {
            MigrateOptions::default()
        } else {
            MigrateOptions::from_json(&engine, options.as_bytes()).unwrap()
        };
        let mut m = engine.migrate_bytes(*container, input, &opts).unwrap();
        let (json, data) = api::migrate_bytes(&engine, *c, input, options.as_bytes()).unwrap();
        assert_eq!(json, m.to_json(&engine), "{what}: the Wasm document");
        assert_eq!(
            data,
            m.output.take().unwrap_or_default(),
            "{what}: the output"
        );
        statuses.insert(m.status.as_str().to_owned());
    }
    assert_eq!(
        statuses,
        keys(&["migrated", "needs-input", "refused", "unchanged"])
    );

    // The usage error: the failure's document is the engine's.
    let bad = br#"{"edits":[{"op":"remove","path":"/nope"}]}"#;
    let e = engine
        .migrate_bytes(
            Container::Fasta,
            &base,
            &MigrateOptions::from_json(&engine, bad).unwrap(),
        )
        .unwrap_err();
    let f = api::migrate_bytes(&engine, 1, &base, bad).unwrap_err();
    assert_eq!(
        f.document.as_deref(),
        Some(e.to_json(&engine).as_str()),
        "usage error document"
    );
    assert_eq!(f.reason, e.usage_code().map(|c| c.as_str()));

    // The ledger: the Wasm merge is `Ledger::rewrite_json`'s bytes.
    let entry = LedgerEntry::new(
        Some("x.fa".to_owned()),
        "FHR".to_owned(),
        format!("{}=", "E".repeat(43)),
        format!("{}A=", "D".repeat(42)),
    );
    let mut ledger = Ledger::from_json_with(&engine, ledger_doc.as_bytes(), "ledger").unwrap();
    ledger.insert(entry).unwrap();
    let entry_json = format!(
        r#"{{"file":"x.fa","header_type":"FHR","old":"{}=","new":"{}A="}}"#,
        "E".repeat(43),
        "D".repeat(42)
    );
    let (_, merged) =
        api::ledger_merge(&engine, ledger_doc.as_bytes(), entry_json.as_bytes()).unwrap();
    assert_eq!(
        String::from_utf8(merged).unwrap(),
        ledger.rewrite_json().unwrap()
    );
}
