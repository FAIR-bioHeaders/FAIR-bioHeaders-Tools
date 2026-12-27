// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::document::{KeyStyle, Sink, Walk, count, file_text, tree, write, write_file_in_room};
use super::failure::{Failure, code, cut_text};
use super::options;
use super::room::{Basis, ENGINE_FIXED, RoomPlan, no_reserve};
use crate::engine::{Container, Engine, EngineError, LimitKind, Operation};
use crate::migrate::document::{ErrorDocument, MigrationDocument};
use crate::migrate::{Ledger, LedgerEntry, MigrateError, MigrateOptions, ReadError};
use crate::value::Value;
use serde_json::Value as Json;

fn engine() -> Engine {
    Engine::new().unwrap()
}

fn example() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/example.fhr.fasta"
    );
    std::fs::read(path).unwrap()
}

/// A finished document, all of whose keys are the document's own.
struct Keys<'a>(&'a Json);

impl Walk for Keys<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        match self.0 {
            Json::Null => sink.null(),
            Json::Bool(b) => sink.bool(*b),
            Json::Number(n) => sink.number_text(&n.to_string()),
            Json::String(s) => sink.string(s),
            Json::Array(items) => {
                sink.begin_array()?;
                for item in items {
                    Keys(item).walk(sink)?;
                }
                sink.end_array()
            }
            Json::Object(items) => {
                sink.begin_object()?;
                for (key, item) in items {
                    sink.key(key)?;
                    Keys(item).walk(sink)?;
                }
                sink.end_object()
            }
        }
    }
}

fn text(doc: &impl Walk, style: KeyStyle) -> String {
    let out = write(doc, style).unwrap();
    assert_eq!(out.len() as u64, count(doc, style), "counted exactly");
    assert_eq!(out.capacity(), out.len(), "one buffer of that size");
    String::from_utf8(out).unwrap()
}

/// T023: the documents the engine builds today, through both sinks. Each
/// walker that replaces one of them adds its own sample.
#[test]
fn documents_are_counted_and_written_as_serde_json_writes_them() {
    let engine = engine();
    let input = example();
    let migrated = engine
        .migrate_bytes(Container::Fasta, &input, &MigrateOptions::default())
        .unwrap();
    let usage = MigrateError::bad_options("a \"quoted\"\n\u{1}\u{7f} \u{2028} é 😀 / \\ message");
    let digest = format!("{}=", "A".repeat(43));
    let mut ledger = Ledger::from_json(b"", "ledger").unwrap();
    ledger
        .insert(LedgerEntry::new(
            Some("a\tb".into()),
            "FHR",
            digest.clone(),
            digest,
        ))
        .unwrap();
    let report = engine
        .verify_bytes(Operation::Verify, Container::Fasta, &input)
        .unwrap();
    let parse = |t: String| serde_json::from_str::<Json>(&t).unwrap();
    // The walkers against themselves: as a value, as text and as a file.
    fn same(what: &str, doc: &impl Walk) {
        let value = tree(doc);
        assert_eq!(text(doc, KeyStyle::Snake), value.to_string(), "{what}");
        assert_eq!(super::document::text(doc), value.to_string(), "{what}");
        let camel = text(doc, KeyStyle::Camel);
        assert_eq!(camel, recased(&value).to_string(), "{what}");
        let file = serde_json::to_string_pretty(&value).unwrap() + "\n";
        assert_eq!(file_text(doc), file, "{what}");
        let mut plans = Vec::new();
        let written = write_file_in_room(doc, "x", &mut |plan| {
            plans.push(*plan);
            Ok(())
        });
        assert_eq!(written.unwrap(), file.as_bytes(), "{what}");
        assert_eq!(plans.len(), 2, "{what}");
        assert!(plans[1].bytes >= file.len(), "{what}");
    }
    same("M9", &MigrationDocument::new(&migrated, &engine));
    same("M9.2", &ErrorDocument::new(&usage, &engine));
    same("ledger", &ledger.rewrite().unwrap());
    same("no entries", &Ledger::default().rewrite().unwrap());
    assert_eq!(
        Ledger::default().to_json(),
        "{\n  \"ledger_version\": \"1.0\",\n  \"entries\": []\n}\n"
    );
    for (what, doc) in [
        ("M9", migrated.to_json_value(&engine)),
        ("M9.2", usage.to_json_value(&engine)),
        ("ledger", parse(ledger.to_json())),
        ("report", parse(report.to_json())),
        (
            "empty",
            serde_json::json!({"a": {}, "b": [], "c": [[], {}, 0]}),
        ),
        ("scalar", serde_json::json!("x")),
    ] {
        same(what, &Keys(&doc));
        assert_eq!(
            text(&Keys(&doc), KeyStyle::Snake),
            doc.to_string(),
            "{what}"
        );
        let camel = text(&Keys(&doc), KeyStyle::Camel);
        assert_eq!(camel, recased(&doc).to_string(), "{what}");
    }
}

/// T036: the report family's documents, written, counted and as a tree.
#[test]
fn report_family_documents() {
    use super::results::{HeaderReportDocument, ReportDocument, StripDocument, WrittenDocument};
    use crate::header_report::{Check, GenomeMatch, HeaderReport, HeaderReportError};
    use serde_json::json;
    fn same(what: &str, doc: &impl Walk) -> Json {
        let value = tree(doc);
        assert_eq!(text(doc, KeyStyle::Snake), value.to_string(), "{what}");
        // The header's metadata and the limits' names are content.
        let recased = recased_around(&value, &["metadata", "limits_applied"]);
        assert_eq!(text(doc, KeyStyle::Camel), recased.to_string(), "{what}");
        value
    }
    let engine = engine();
    let input = example();
    let report = engine
        .verify_bytes(Operation::Verify, Container::Fasta, &input)
        .unwrap();
    let valid = same("valid", &ReportDocument(&report));
    assert_eq!(valid["outcome"], "valid");
    assert_eq!(
        valid["metadata"],
        report.metadata.as_ref().unwrap().to_json()
    );
    assert_eq!(valid["checksum"]["matches"], true);
    let limits = &report.provenance.limits_applied;
    let (name, limit, raised) = &limits[0];
    let applied = &valid["provenance"]["limits_applied"];
    assert_eq!(applied[name], json!({"value": limit, "raised": raised}));
    assert_eq!(applied.as_object().unwrap().len(), limits.len());
    // A limit's name keeps its form where the document's keys do not.
    let camel = text(&ReportDocument(&report), KeyStyle::Camel);
    assert!(camel.contains("\"limitsApplied\":{") && camel.contains("\"header_bytes\":{"));

    let bad = engine
        .verify_bytes(Operation::Verify, Container::Fasta, b";~a: [\n>s\nA\n")
        .unwrap();
    let rejected = same("rejected", &ReportDocument(&bad));
    assert_eq!(rejected["metadata"], Json::Null);
    let d = &bad.diagnostics[0];
    let why = rejected["diagnostics"][0].clone();
    assert_eq!(why["message"], d.message);

    let doc = WrittenDocument::Written {
        header_type: "FHR",
        checksum: None,
        output_bytes: 7,
        warnings: std::slice::from_ref(d),
    };
    let written = json!({"status": "written", "header_type": "FHR", "checksum": null,
        "output_bytes": 7, "warnings": [why], "diagnostic": null});
    assert_eq!(same("written", &doc).to_string(), written.to_string());
    let written = json!({"status": "rejected", "header_type": null, "checksum": null,
        "output_bytes": 0, "warnings": [], "diagnostic": why});
    let doc = WrittenDocument::Rejected(d);
    assert_eq!(same("not written", &doc).to_string(), written.to_string());

    let (_, summary) = engine.strip_bytes(Container::Fasta, &input).unwrap();
    let stripped = json!({"status": "stripped", "header_lines": summary.header_lines,
        "header_bytes": summary.header_bytes, "payload_bytes": summary.payload_bytes,
        "written_bytes": summary.payload_bytes, "diagnostic": null});
    let doc = StripDocument::Stripped(&summary);
    assert_eq!(same("stripped", &doc).to_string(), stripped.to_string());
    let stripped = json!({"status": "rejected", "header_lines": null, "header_bytes": null,
        "payload_bytes": null, "written_bytes": 5, "diagnostic": why});
    let doc = StripDocument::Rejected {
        diagnostic: d,
        written_bytes: 5,
    };
    assert_eq!(same("not stripped", &doc).to_string(), stripped.to_string());

    let read = engine.gff3_header_report("a.gff3", b"##gff-version 3\n", None);
    let headers = same("header report", &HeaderReportDocument::new(&read).unwrap());
    assert_eq!(headers["status"], "report");
    assert_eq!(headers["report"]["present"], false);
    // Every key, in order, against a document written out here.
    let check = |ok, message: &str| Check {
        ok,
        message: message.into(),
    };
    let full = Ok(HeaderReport {
        present: true,
        header_type: Some("FHGFF3".into()),
        placement: check(Some(true), "p"),
        yaml: check(Some(false), "y"),
        checksum: check(None, "c"),
        schema: check(Some(true), "s"),
        genome_link: check(Some(true), "l"),
        genome_match: Some(GenomeMatch::Matched),
        genome_detail: "d".into(),
        warnings: vec!["w".into()],
        inexact: vec!["yaml", "schema"],
        reference_raises: Some(("TypeError".into(), "m".into())),
    });
    let expected = json!({"status": "report", "report": {
        "present": true, "header_type": "FHGFF3",
        "placement": {"ok": true, "message": "p"}, "yaml": {"ok": false, "message": "y"},
        "checksum": {"ok": null, "message": "c"}, "schema": {"ok": true, "message": "s"},
        "genome_link": {"ok": true, "message": "l"}, "genome_match": GenomeMatch::Matched.as_str(),
        "genome_detail": "d", "warnings": ["w"]},
        "inexact": ["yaml", "schema"], "reference_raises": {"type": "TypeError", "message": "m"},
        "raised": null, "diagnostic": null});
    let found = same("full", &HeaderReportDocument::new(&full).unwrap());
    assert_eq!(found.to_string(), expected.to_string());
    let failed = Err(HeaderReportError::Engine(EngineError::Cancelled));
    assert_eq!(
        HeaderReportDocument::new(&failed).unwrap_err(),
        &EngineError::Cancelled
    );
    let raised = Err(HeaderReportError::Raised {
        python_type: "ValueError".into(),
        message: "a \"b\"".into(),
        message_exact: false,
    });
    let limit = Err(HeaderReportError::Limit(Box::new(d.clone())));
    for (result, status, raised, diagnostic) in [
        (
            raised,
            "raised",
            json!({"type": "ValueError", "message": "a \"b\"", "exact": false}),
            Json::Null,
        ),
        (limit, "limit", Json::Null, why),
    ] {
        let expected = json!({"status": status, "report": null, "inexact": [],
            "reference_raises": null, "raised": raised, "diagnostic": diagnostic});
        let found = same(status, &HeaderReportDocument::new(&result).unwrap());
        assert_eq!(found.to_string(), expected.to_string());
    }
}

/// T040: the documents of SeqCol, vitalStats, parent links and FHGM, each
/// key in order against a document written out here.
#[test]
fn computed_family_documents() {
    use super::computed::{FhgmDocument, ParentLinksDocument, SeqColDocument, VitalStatsDocument};
    use super::results::ReportDocument;
    use crate::fhgm::{
        ChecksumVerdict, FhgmError, FhgmReport, Pointer, RuleEvidence, SnapshotEvidence, Verdict,
    };
    use crate::header_report::ReferenceParent;
    use crate::parentlink::{
        Claim, ClaimVerdict, NotCheckedReason, ParentDisposition, ParentLinkReport,
        ParentLinkStatus, ParentRow,
    };
    use crate::seqcol::{SeqCol, SeqColError};
    use crate::vitalstats::{VitalStats, VitalStatsError};
    use serde_json::json;
    let is = |what: &str, doc: &dyn Fn(KeyStyle) -> String, content: &[&str], expected: &Json| {
        assert_eq!(doc(KeyStyle::Snake), expected.to_string(), "{what}");
        let camel = recased_around(expected, content);
        assert_eq!(doc(KeyStyle::Camel), camel.to_string(), "{what}");
    };
    let engine = engine();
    let bad = engine
        .verify_bytes(Operation::Verify, Container::Fasta, b";~a: [\n>s\nA\n")
        .unwrap();
    let d = &bad.diagnostics[0];
    let why = tree(&super::results::DiagnosticDocument(d));

    // SeqCol.
    let collection = SeqCol {
        names: vec!["a\"b".into(), "\u{1}".into()],
        lengths: vec![0, u64::MAX],
        sequences: vec!["SQ.x".into(), "SQ.y".into()],
        warnings: vec!["w".into()],
    };
    let level1 = collection.level1();
    let empty = json!({"status": "", "digest": null, "level1": null, "names": [], "lengths": [],
        "sequences": [], "warnings": [], "message": null, "diagnostic": null});
    let computed = json!({"status": "computed", "digest": level1.digest(),
        "level1": {"names": level1.names, "lengths": level1.lengths,
            "sequences": level1.sequences},
        "names": ["a\"b", "\u{1}"], "lengths": [0, u64::MAX], "sequences": ["SQ.x", "SQ.y"],
        "warnings": ["w"], "message": null, "diagnostic": null});
    let with = |base: &Json, changes: &[(&str, Json)]| {
        let mut out = base.clone();
        for (key, value) in changes {
            assert!(out.get(*key).is_some(), "{key}");
            out[*key] = value.clone();
        }
        out
    };
    let rejected = with(
        &empty,
        &[("status", json!("rejected")), ("diagnostic", why.clone())],
    );
    for (result, expected) in [
        (Ok(collection), computed),
        (
            Err(SeqColError::Data("m".into())),
            with(
                &empty,
                &[("status", json!("not-utf8")), ("message", json!("m"))],
            ),
        ),
        (
            Err(SeqColError::Framing(Box::new(d.clone()))),
            rejected.clone(),
        ),
        (Err(SeqColError::Limit(Box::new(d.clone()))), rejected),
    ] {
        let doc = SeqColDocument::new(&result).unwrap();
        is("SeqCol", &|style| text(&doc, style), &[], &expected);
    }
    for failed in [
        SeqColError::OutOfMemory("m".into()),
        SeqColError::Engine(EngineError::Cancelled),
    ] {
        assert!(SeqColDocument::new(&Err(failed)).is_err());
    }

    // vitalStats.
    let stats = |contig_nx, gc_hundredths| VitalStats {
        total_base_pairs: 9,
        number_contigs: 2,
        number_scaffolds: 1,
        contig_nx,
        scaffold_nx: [5, 6, 7, 8],
        gc_hundredths,
    };
    let empty = json!({"status": "", "total_base_pairs": null, "number_contigs": null,
        "number_scaffolds": null, "contig_nx": null, "scaffold_nx": null, "gc_hundredths": null,
        "warnings": [], "message": null, "diagnostic": null});
    let computed = with(
        &empty,
        &[
            ("status", json!("computed")),
            ("total_base_pairs", json!(9)),
            ("number_contigs", json!(2)),
            ("number_scaffolds", json!(1)),
            ("scaffold_nx", json!([5, 6, 7, 8])),
        ],
    );
    let full = [
        ("contig_nx", json!([1, 2, 3, 4])),
        ("gc_hundredths", json!(5000)),
        ("warnings", json!(["w"])),
    ];
    for (result, expected) in [
        (
            Ok((stats(Some([1, 2, 3, 4]), Some(5000)), vec!["w".to_owned()])),
            with(&computed, &full),
        ),
        (Ok((stats(None, None), Vec::new())), computed),
        (
            Err(VitalStatsError::Data("m".into())),
            with(
                &empty,
                &[("status", json!("no-stats")), ("message", json!("m"))],
            ),
        ),
        (
            Err(VitalStatsError::Framing(Box::new(d.clone()))),
            with(
                &empty,
                &[("status", json!("rejected")), ("diagnostic", why.clone())],
            ),
        ),
    ] {
        let doc = VitalStatsDocument::new(&result).unwrap();
        is("vitalStats", &|style| text(&doc, style), &[], &expected);
    }
    for failed in [
        VitalStatsError::OutOfMemory("m".into()),
        VitalStatsError::Engine(EngineError::Cancelled),
    ] {
        assert!(VitalStatsDocument::new(&Err(failed)).is_err());
    }

    // Parent links: each verdict, disposition and view.
    let claim =
        |index, header_type: &str, checksum: &str, relationship: Option<&str>, verdict| Claim {
            index,
            header_type: header_type.into(),
            checksum: checksum.into(),
            relationship: relationship.map(Into::into),
            verdict,
        };
    let not_checked = |reason| ClaimVerdict::NotChecked { reason };
    let metadata = Value::Object(vec![("a_b".into(), Value::Null)]);
    let views = [
        ReferenceParent::Read {
            checksum: "c".into(),
            header_type: Some("FHR".into()),
            metadata: metadata.clone(),
        },
        ReferenceParent::Unread {
            reason: "r".into(),
            reason_exact: true,
        },
        ReferenceParent::Raised {
            python_type: "T".into(),
            message: "m".into(),
            message_exact: false,
        },
        ReferenceParent::Limit(Box::new(d.clone())),
    ];
    let dispositions = [
        ParentDisposition::RecordedMatch,
        ParentDisposition::NotRecorded,
        ParentDisposition::ComparedNoMatch,
        ParentDisposition::Unchecked {
            code: "C".into(),
            message: "why".into(),
        },
    ];
    let rows = views
        .into_iter()
        .zip(dispositions)
        .map(|(reference, disposition)| ParentRow {
            label: "l\u{7f}".into(),
            disposition,
            report: bad.clone(),
            reference,
        });
    let links = ParentLinkReport {
        status: ParentLinkStatus::Fail,
        require_all: true,
        claims: vec![
            claim(
                0,
                "FHR",
                "x",
                Some("r"),
                ClaimVerdict::CheckedPass {
                    parents: vec![0, 2],
                },
            ),
            claim(
                1,
                "FHR",
                "y",
                None,
                ClaimVerdict::CheckedFail { compared: vec![1] },
            ),
            claim(
                2,
                "FHR",
                "z",
                None,
                not_checked(NotCheckedReason::NoReadableParentOfType {
                    header_type: "FHR".into(),
                    unreadable: vec![3],
                }),
            ),
            claim(
                3,
                "FHR",
                "z",
                None,
                not_checked(NotCheckedReason::NoSuppliedParentOfType {
                    header_type: "FHR".into(),
                }),
            ),
            claim(
                4,
                "",
                "",
                None,
                not_checked(NotCheckedReason::IncompleteClaim),
            ),
        ],
        parents: rows.collect(),
        target: bad.outcome,
        target_report: bad.clone(),
        diagnostics: vec![d.clone(), d.clone()],
        diagnostic_parents: vec![Some(3), None],
        notices: vec!["n"],
    };
    let report = tree(&ReportDocument(&bad));
    let claimed = |index: usize,
                   kind: Option<&str>,
                   checksum: Option<&str>,
                   relationship: Option<&str>,
                   verdict: &str,
                   reason: Option<&str>,
                   parents: &[usize]| {
        json!({"index": index, "header_type": kind, "checksum": checksum,
            "relationship": relationship, "verdict": verdict, "reason": reason,
            "parents": parents})
    };
    let view = json!({"status": "", "checksum": null, "header_type": null, "metadata": null,
        "reason": null, "type": null, "message": null, "exact": null, "diagnostic": null});
    let row = |disposition: &str, code: Option<&str>, message: Option<&str>, reference: Json| {
        json!({"label": "l\u{7f}", "disposition": disposition, "code": code, "message": message,
            "report": report, "reference": reference})
    };
    let placed = |parent: Option<usize>| {
        let mut out = why.clone();
        out["parent"] = json!(parent);
        out
    };
    let expected = json!({"status": "fail", "require_all": true, "claims": [
            claimed(0, Some("FHR"), Some("x"), Some("r"), "checked-pass", None, &[0, 2]),
            claimed(1, Some("FHR"), Some("y"), None, "checked-fail", None, &[1]),
            claimed(2, Some("FHR"), Some("z"), None, "not-checked",
                Some("no-readable-parent-of-type"), &[3]),
            claimed(3, Some("FHR"), Some("z"), None, "not-checked",
                Some("no-supplied-parent-of-type"), &[]),
            claimed(4, None, None, None, "not-checked", Some("incomplete-claim"), &[]),
        ],
        "parents": [
            row("recorded-match", None, None, with(&view, &[("status", json!("read")),
                ("checksum", json!("c")), ("header_type", json!("FHR")),
                ("metadata", json!({"a_b": null}))])),
            row("not-recorded", None, None, with(&view, &[("status", json!("unread")),
                ("reason", json!("r")), ("exact", json!(true))])),
            row("compared-no-match", None, None, with(&view, &[("status", json!("raised")),
                ("type", json!("T")), ("message", json!("m")), ("exact", json!(false))])),
            row("unchecked", Some("C"), Some("why"), with(&view, &[("status", json!("limit")),
                ("diagnostic", why.clone())])),
        ],
        "target": report, "diagnostics": [placed(Some(3)), placed(None)], "notices": ["n"]});
    let doc = ParentLinksDocument(&links);
    let content = ["metadata", "limits_applied"];
    is(
        "parent links",
        &|style| text(&doc, style),
        &content,
        &expected,
    );

    // FHGM: a report with every member, then each error.
    let evidence = || {
        let row = RuleEvidence {
            status: Verdict::Reject,
            reason: "k".into(),
        };
        std::iter::once(("K_1".to_owned(), row)).collect::<std::collections::BTreeMap<_, _>>()
    };
    let report = FhgmReport {
        label: "L".into(),
        contract: json!({"modelContractVersion": "0.1", "a_b": [1, 1.5, true, null]}),
        model: Verdict::Reject,
        header: Verdict::Pass,
        checksum: ChecksumVerdict::Verify,
        feature: Verdict::NotRun,
        feature_reason: "f".into(),
        rule: Some("K1".into()),
        reason: Some("r".into()),
        base: Some("b".into()),
        base_sha256: Some("s".into()),
        records: Some(2),
        pointers: vec![Pointer {
            model_id: "a'\n\u{7f}".into(),
            verdict: "v".into(),
            detail: "d".into(),
        }],
        history: 1,
        disclosure: Some("x".into()),
        rules: evidence(),
        snapshots: vec![SnapshotEvidence {
            subject: "s".into(),
            rules: evidence(),
        }],
        warnings: vec!["w".into()],
        inexact: vec!["reason"],
        divergences: vec!["g"],
    };
    let rules = json!({"K_1": {"status": "reject", "reason": "k"}});
    let empty = json!({"status": "", "report": null, "inexact": [], "divergences": [],
        "message": null, "raised": null, "diagnostic": null});
    let body = json!({"label": "L",
        "contract": {"modelContractVersion": "0.1", "a_b": [1, 1.5, true, null]},
        "model": "reject", "header": "pass", "checksum": "verify", "feature": "not-run",
        "feature_reason": "f", "rule": "K1", "reason": "r", "base": "b", "base_sha256": "s",
        "records": 2,
        "pointers": [{"modelId": "a'\n\u{7f}", "verdict": "v", "detail": "d"}],
        "history": 1, "disclosure": "x", "rules": rules,
        "snapshots": [{"subject": "s", "rules": rules}], "warnings": ["w"],
        "lines": ["L: model result: reject (K1): r", "L: released FHGFF3 header: pass",
            "L: file checksum: verify", "L: GFF3 feature syntax/biology: not-run - f",
            "L: base: b (sha256 s)", "L: records: 2; prior snapshots supplied: 1",
            "L: model \"a'\\n\\x7f\" predecessor is v: d",
            "L: a resolvable pointer identifies a predecessor record; it never asserts curator \
             acceptance",
            "L: x"]});
    let expected = with(
        &empty,
        &[
            ("status", json!("report")),
            ("report", body.clone()),
            ("inexact", json!(["reason"])),
            ("divergences", json!(["g"])),
        ],
    );
    assert_eq!(json!(report.lines()), body["lines"], "the lines, built");
    let doc = FhgmDocument::new(Ok(&report)).unwrap();
    is(
        "FHGM",
        &|style| text(&doc, style),
        &["contract", "rules"],
        &expected,
    );
    let bare = FhgmReport {
        rule: None,
        reason: None,
        base: None,
        base_sha256: None,
        records: None,
        pointers: Vec::new(),
        disclosure: None,
        ..report
    };
    let found = tree(&FhgmDocument::new(Ok(&bare)).unwrap());
    let lines = json!([
        "L: model result: reject",
        "L: released FHGFF3 header: pass",
        "L: file checksum: verify",
        "L: GFF3 feature syntax/biology: not-run - f",
        "L: base: not selected",
        "L: records: unread; prior snapshots supplied: 1"
    ]);
    assert_eq!(found["report"]["lines"], lines);
    assert_eq!(json!(bare.lines()), lines);
    let raised = FhgmError::Raised {
        python_type: "T".into(),
        message: "m".into(),
        message_exact: true,
        divergences: vec!["g"],
    };
    for (error, expected) in [
        (
            FhgmError::Lane("m".into()),
            with(
                &empty,
                &[("status", json!("lane")), ("message", json!("m"))],
            ),
        ),
        (
            raised,
            with(
                &empty,
                &[
                    ("status", json!("raised")),
                    ("divergences", json!(["g"])),
                    (
                        "raised",
                        json!({"type": "T", "message": "m", "exact": true}),
                    ),
                ],
            ),
        ),
        (
            FhgmError::Limit(Box::new(d.clone())),
            with(
                &empty,
                &[("status", json!("limit")), ("diagnostic", why.clone())],
            ),
        ),
    ] {
        let doc = FhgmDocument::new(Err(&error)).unwrap();
        is("an FHGM error", &|style| text(&doc, style), &[], &expected);
    }
    let failed = FhgmError::Engine(EngineError::Cancelled);
    assert!(FhgmDocument::new(Err(&failed)).is_err());
}

/// `value` with every key in `camelCase`, by the C ABI's rule.
fn recased(value: &Json) -> Json {
    recased_around(value, &[])
}

/// [`recased`], with what the members named in `content` hold as it is: a
/// document's content keeps its keys.
fn recased_around(value: &Json, content: &[&str]) -> Json {
    match value {
        Json::Array(items) => items.iter().map(|v| recased_around(v, content)).collect(),
        Json::Object(items) => items
            .iter()
            .map(|(k, v)| {
                let mut parts = k.split('_');
                let mut key = parts.next().unwrap().to_owned();
                for part in parts {
                    let mut chars = part.chars();
                    key.extend(chars.next().into_iter().flat_map(char::to_uppercase));
                    key.push_str(chars.as_str());
                }
                let kept = content.contains(&k.as_str());
                (
                    key,
                    if kept {
                        v.clone()
                    } else {
                        recased_around(v, content)
                    },
                )
            })
            .collect(),
        other => other.clone(),
    }
}

#[test]
fn camel_case_is_for_the_documents_keys_only() {
    struct Mixed(Value);
    impl Walk for Mixed {
        fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
            sink.begin_object()?;
            for key in ["report_version", "a__b", "_x", "y_", "é_ß", "plain"] {
                sink.key(key)?;
                sink.null()?;
            }
            sink.key("from_value")?;
            self.0.walk(sink)?;
            sink.end_object()
        }
    }
    let content = Value::Object(vec![
        ("snake_key".into(), Value::Bool(true)),
        ("q\"\u{2}".into(), Value::Array(vec![Value::Null])),
    ]);
    assert_eq!(
        text(&Mixed(content), KeyStyle::Camel),
        concat!(
            r#"{"reportVersion":null,"aB":null,"X":null,"y":null,"éSS":null,"plain":null,"#,
            r#""fromValue":{"snake_key":true,"q\"\u0002":[null]}}"#
        )
    );
}

/// Every character class of a string, and exact numbers, as `serde_json`
/// writes them.
#[test]
fn record_content_is_written_exactly() {
    let every: String = (0..0x300)
        .chain([0x2028, 0xfffd, 0x1f600, 0x10ffff])
        .filter_map(char::from_u32)
        .collect();
    let numbers = "[0,-0,1.50,1e3,9e999,1e-400,18446744073709551617,-0.0]";
    let limits = crate::yaml::YamlLimits {
        nodes: 100,
        depth: 9,
        scalar_bytes: 9999,
    };
    let numbers = crate::json::load(numbers, limits).unwrap().value.unwrap();
    let value = Value::Object(vec![
        (every.clone(), Value::String(every)),
        ("n".into(), numbers),
    ]);
    assert_eq!(text(&value, KeyStyle::Camel), value.to_json().to_string());
}

#[test]
fn a_document_that_changes_between_the_passes_is_not_returned() {
    /// A number of these digits in each pass.
    struct Changes([usize; 2], std::cell::Cell<usize>);
    impl Walk for Changes {
        fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
            let pass = self.1.replace(self.1.get() + 1);
            sink.number_text(&"1".repeat(self.0[pass]))
        }
    }
    let run = |digits| {
        let doc = Changes(digits, 0.into());
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            write(&doc, KeyStyle::Snake)
        }))
    };
    assert_eq!(run([3, 3]).unwrap().unwrap(), b"111");
    for digits in [[1, 2], [2, 1]] {
        let result = run(digits);
        // A debug build asserts; a release build returns the failure.
        assert_eq!(result.is_err(), cfg!(debug_assertions), "{digits:?}");
        if let Ok(written) = result {
            assert_eq!(written.unwrap_err().code, code::INTERNAL);
        }
    }
}

/// Contract BL-4.
#[test]
fn failures_follow_the_table() {
    let engine = engine();
    let io = || EngineError::io(&std::io::Error::other("disk"));
    let state = || EngineError::State {
        message: "finished".into(),
    };
    for (failure, code, reason, message, document) in [
        (
            Failure::bad_argument("container 9"),
            code::INVALID_ARGUMENT,
            Some("bad-options"),
            "bad-options: container 9",
            true,
        ),
        (
            Failure::migrate(MigrateError::out_of_memory("holding it")),
            code::RANGE,
            None,
            "out of memory: holding it",
            true,
        ),
        (
            Failure::migrate(io().into()),
            code::IO,
            None,
            "I/O error: disk",
            true,
        ),
        (
            Failure::migrate(state().into()),
            code::STATE,
            None,
            "invalid state: finished",
            true,
        ),
        (
            Failure::from(&io()),
            code::IO,
            None,
            "I/O error: disk",
            false,
        ),
        (
            Failure::from(&EngineError::Cancelled),
            code::CANCELLED,
            None,
            "cancelled",
            false,
        ),
        (
            Failure::state("committed twice"),
            code::STATE,
            None,
            "committed twice",
            false,
        ),
    ] {
        assert_eq!((failure.code, failure.reason), (code, reason), "{message}");
        assert_eq!(failure.message, message);
        assert_eq!(failure.document(&engine).is_some(), document, "{message}");
    }
    // The gzip decoder's: the text for the caller, not the error's own.
    let memory = crate::gzip::DecoderMemory {
        what: "x",
        bytes: 9,
    };
    let failure = Failure::from(&EngineError::DecoderMemory(memory.clone()));
    assert_eq!(failure.code, code::RANGE);
    assert_eq!(failure.message, memory.out_of_memory_message());
    let m = |message: &str| message.to_owned();
    for (error, code) in [
        (EngineError::InvalidArgument { message: m("x") }, 3),
        (EngineError::IncompatibleProfile { message: m("x") }, 8),
        (EngineError::Internal { message: m("x") }, 9),
    ] {
        let failure = Failure::from(&error);
        assert_eq!((failure.code, failure.message), (code, error.to_string()));
    }
}

#[test]
fn a_cut_message_is_its_first_kib_and_a_note() {
    assert_eq!(cut_text(&"x".repeat(1024)), "x".repeat(1024));
    let cut = |s: String| cut_text(&s);
    let note = " [cut: memory ran out]";
    assert_eq!(cut("x".repeat(1025)), format!("{}{note}", "x".repeat(1024)));
    // Whole characters, and nothing after the first that was dropped.
    assert_eq!(cut("é".repeat(600)), format!("{}{note}", "é".repeat(512)));
    // Written in pieces, as errors are.
    let (x, e, y) = ("x".repeat(1023), "é", "y");
    let cut = cut_text(&format_args!("{x}{e}{y}"));
    assert_eq!(cut, format!("{x}{note}"));
}

/// T021: the text's delimiters bound the nodes, up to the reader's limit.
#[test]
fn a_read_plan_covers_every_value_up_to_the_limit() {
    let bytes = |text: &str, limit| RoomPlan::read_json("x", text.as_bytes(), limit).bytes;
    let fixed = bytes("", 0) - (bytes("[,,,,", 1) - bytes("[,,,,", 0));
    let per_byte = bytes("  ", 9) - bytes(" ", 9);
    let per_item = bytes(",", 9) - bytes(" ", 9);
    let per_member = bytes(":", 9) - bytes(" ", 9);
    assert!(per_byte >= 10, "a repeated key's message: see READ_BYTE");
    assert!(per_item >= 4 * std::mem::size_of::<Value>());
    assert!(per_member >= 4 * std::mem::size_of::<(String, Value)>());
    // Its members, and its other values with one cut off.
    for (text, members, items) in [
        ("", 0, 2),
        ("0", 0, 2),
        ("[0,0", 0, 4),
        (r#"{"a":[]}"#, 1, 3),
        (r#"{"a":0,"b":0}"#, 2, 3),
    ] {
        for limit in [0, 1, 2, 3, 4, 20_000, u64::MAX] {
            let most = usize::try_from(limit)
                .unwrap_or(usize::MAX)
                .saturating_add(1)
                .saturating_mul(per_member);
            let nodes = most.min(members * per_member + items * per_item);
            let expected = fixed + text.len() * per_byte + nodes;
            assert_eq!(bytes(text, limit), expected, "{text} {limit}");
        }
    }
    // An escaped delimiter in a string takes nothing away.
    let (plain, escaped) = (r#"["a",1]"#, r#"["\u002c",1]"#);
    assert!(bytes(escaped, 9) > bytes(plain, 9));
    let plan = RoomPlan::read_json("x", b"[0,0", 3);
    let (len, values, node_limit) = (4, 4, 3);
    let basis = Basis::PerByte {
        len,
        values,
        node_limit,
    };
    assert_eq!(plan.basis, basis);
    // The bound itself: no text of up to 7 of these bytes has more values
    // than it says, read whole or up to where it fails (`nodes` counts
    // both), and some have as many.
    let mut reached = false;
    for len in 0..=7u32 {
        for mut n in 0..8usize.pow(len) {
            let mut text = String::new();
            for _ in 0..len {
                text.push(char::from(b"[],0{}\":"[n % 8]));
                n /= 8;
            }
            let Basis::PerByte { values, .. } =
                RoomPlan::read_json("x", text.as_bytes(), u64::MAX).basis
            else {
                unreachable!()
            };
            // Refused for its nodes only when it holds more than the limit.
            let limits = crate::yaml::YamlLimits {
                nodes: values as u64,
                depth: 100,
                scalar_bytes: 100,
            };
            let over =
                crate::json::load(&text, limits).is_err_and(|e| ReadError::from(e).over_limit);
            assert!(!over, "{text}: more than {values} values");
            let fewer = crate::yaml::YamlLimits {
                nodes: values as u64 - 2,
                ..limits
            };
            reached |=
                crate::json::load(&text, fewer).is_err_and(|e| ReadError::from(e).over_limit);
        }
    }
    assert!(reached, "a text whose values are all but the one cut off");
}

/// The layer reads what `MigrateOptions` reads, with its errors.
#[test]
fn migrate_options_read_as_the_engine_reads_them() {
    let engine = crate::engine::EngineBuilder::new()
        .limit(LimitKind::MetadataBytes, 400)
        .build()
        .unwrap();
    let long = format!(r#"{{"label":"{}"}}"#, "x".repeat(400));
    for json in [
        r#"{"operations":[{"op":"add","path":"/a","value":1.50}],"edits":[{"op":"remove","path":"/b"}],"check_only":true,"label":"l"}"#,
        r#"{"ledger":[{"source":"s","document":""}]}"#,
        r#"{"label":"a","label":"b"}"#,
        r#"{"label":1}"#,
        r#"{"zzz":1}"#,
        r#"{"operations":[{"op":"move","path":"/a","from":"/b"}]}"#,
        r#"{"operations":[{"op":"add","path":"a","value":1}]}"#,
        r#"{"operations":[{"op":"add","path":"/a","value":NaN}]}"#,
        r#"{"label":NaN}"#,
        "[]",
        "{",
        "\u{feff}{}",
        &long,
    ] {
        let mut plans = Vec::new();
        let layer = options::migrate(&engine, json.as_bytes(), &mut |p| {
            plans.push(*p);
            Ok(())
        });
        match (layer, MigrateOptions::from_json(&engine, json.as_bytes())) {
            (Ok(a), Ok(b)) => {
                assert_eq!(format!("{:?}", a.options), format!("{b:?}"), "{json}");
                assert!(a.later.bytes > 0);
                assert_eq!(plans.len(), 2, "{json}: read, then built");
            }
            (Err(a), Err(b)) => {
                assert_eq!(a.message, b.to_string(), "{json}");
                assert_eq!(a.reason, b.usage_code().map(|c| c.as_str()), "{json}");
                assert_eq!(
                    a.document(&engine).map(|d| tree(&d)),
                    Some(b.to_json_value(&engine))
                );
            }
            (a, b) => panic!("{json}: {a:?} and {b:?}"),
        }
        assert_eq!(plans.is_empty(), json.len() > 400, "{json}");
    }
    let empty = options::migrate(&engine, b"", &mut |_| panic!("no room")).unwrap();
    assert!(empty.later.bytes > 0, "the engine's small blocks");
    let no_room = &mut |_: &RoomPlan| panic!("no room");
    let part = options::migrate_part(&engine, "label", b"1", no_room).unwrap_err();
    assert_eq!(
        part.message,
        "bad-options: \"label\" is not a JSON-text option"
    );
    let part = options::migrate_part(
        &engine,
        "edits",
        br#"[{"op":"remove","path":"/b"}]"#,
        &mut no_reserve,
    );
    assert_eq!(part.unwrap().options.edits.len(), 1);
}

/// A refused room is the call's failure, whichever step asked for it.
#[test]
fn a_refused_room_stops_the_reader() {
    let engine = engine();
    for allowed in 0..2 {
        let mut asked = 0;
        let failure = options::migrate(&engine, br#"{"zzz":1}"#, &mut |plan| {
            asked += 1;
            if asked > allowed {
                return Err(Failure::new(code::RANGE, plan.what));
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(asked, allowed + 1);
        assert_eq!(
            (failure.code, failure.message.as_str()),
            (code::RANGE, "read the migrate options")
        );
    }
}

#[test]
fn ledger_entries() {
    let engine = engine();
    let read = |t: &str| options::ledger_entry(&engine, t.as_bytes(), &mut no_reserve);
    for none in ["", " \n", "null", " null ", "\t\r\nnull\n", "\u{c}null"] {
        assert!(read(none).unwrap().is_none(), "{none:?}");
    }
    let entry = read(r#"{"file":null,"header_type":"FHR","old":"a","new":"b"}"#);
    assert_eq!(
        entry.unwrap(),
        Some(LedgerEntry::new(None, "FHR", "a", "b"))
    );
    for (json, message) in [
        ("[0,0]", "must be a ledger_entry object or null"),
        ("\u{b}null", "must be a ledger_entry object or null"),
        ("{", "not a ledger_entry: "),
        (
            r#"{"file":NaN,"header_type":"FHR","old":"a","new":"b"}"#,
            "not a ledger_entry: a number at file is not finite (R13)",
        ),
        (
            r#"{"file":-Infinity,"header_type":"FHR","old":"a","new":"b"}"#,
            "not a ledger_entry: a number at file is not finite (R13)",
        ),
        (
            r#"{"old":"a","old":"b"}"#,
            "Duplicate JSON object key: 'old'",
        ),
        (r#"{"x":"a"}"#, "unknown key \"x\""),
        (r#"{"file":1}"#, "file must be a string or null"),
        (r#"{"old":1}"#, "old must be a string"),
        (r#"{"header_type":"F","old":"a"}"#, "new must be a string"),
    ] {
        let failure = read(json).unwrap_err();
        assert_eq!(failure.reason, Some("bad-options"), "{json}");
        assert!(failure.message.contains(message), "{json}: {failure:?}");
    }
}

#[test]
fn engine_options() {
    let read = |t: &str| options::engine(t.as_bytes(), &mut no_reserve);
    let built = read(
        r#"{"profile":"family-1","limits":{"header_bytes":1000},"raise_limits":{"yaml_depth":128},"draft_lanes":["fht"]}"#,
    )
    .unwrap()
    .build()
    .unwrap();
    assert_eq!(built.limit(LimitKind::HeaderBytes), Some(1000));
    assert_eq!(built.limit(LimitKind::YamlDepth), Some(128));
    assert!(read("").unwrap().build().is_ok() && read(" {} ").unwrap().build().is_ok());
    let lanes = format!(r#"{{"draft_lanes":[{}0]}}"#, "0,".repeat(20_001));
    let over = " ".repeat(LimitKind::MetadataBytes.default_value().unwrap() as usize + 1);
    let binary = options::engine(b"{\xff}", &mut no_reserve).err().unwrap();
    assert_eq!(binary.message, "options are not UTF-8");
    // Options that are refused never need the engine's own room.
    for (text, steps) in [
        (&*over, 0),
        (" [0,0]", 0),
        ("{", 1),
        (r#"{"zzz":0}"#, 2),
        ("{}", 3),
        ("", 1),
    ] {
        let mut asked = Vec::new();
        let read = options::engine(text.as_bytes(), &mut |plan| {
            asked.push(plan.bytes);
            Ok(())
        });
        assert_eq!(asked.len(), steps);
        // Only accepted options ask for it, once and last.
        let engine = asked.iter().position(|&b| b >= ENGINE_FIXED);
        assert_eq!(engine, read.is_ok().then(|| steps - 1), "{asked:?}");
    }
    let long = format!(r#"{{"profile":"{}"}}"#, "x".repeat((1 << 20) + 1));
    for (json, message) in [
        (&*lanes, "options are over a limit: "),
        (&*over, "options are over the metadata_bytes limit ("),
        (&*long, "options are over a limit: "),
        (
            r#"{"profile":NaN}"#,
            "options are not JSON: a number at profile is not finite (R13)",
        ),
        // F3: `serde_json` kept the last of two.
        (
            r#"{"profile":"python","profile":"family-1"}"#,
            "options are not JSON: Duplicate JSON object key: 'profile'",
        ),
        ("{", "options are not JSON: "),
        ("[]", "options must be a JSON object"),
        (r#"{"profile":1}"#, "profile must be a string"),
        (r#"{"limits":[]}"#, "limits must be an object"),
        (r#"{"limits":{"x":1}}"#, "unknown limit \"x\""),
        (
            r#"{"limits":{"header_bytes":1.0}}"#,
            "limit header_bytes must be an integer >= 0",
        ),
        (
            r#"{"raise_limits":{"header_bytes":-1}}"#,
            "limit header_bytes must be an integer >= 0",
        ),
        (r#"{"draft_lanes":"fht"}"#, "draft_lanes must be an array"),
        (r#"{"draft_lanes":[1]}"#, "a draft lane must be a string"),
        (r#"{"zzz":[]}"#, "unknown option \"zzz\""),
    ] {
        let Err(failure) = read(json) else {
            panic!("{json}: read");
        };
        assert_eq!((failure.code, failure.reason), (3, None), "{json}");
        assert!(failure.message.starts_with(message), "{json}: {failure:?}");
        assert!(failure.error.is_none());
    }
}

#[test]
fn the_start_of_a_text() {
    use super::document::start_of;
    assert_eq!(start_of("abc", 10, 10), "abc");
    assert_eq!(start_of("abc", 2, 10), "ab");
    // Whole characters, and what they take escaped.
    assert_eq!(start_of("a\u{e9}\u{e9}", 4, 10), "a\u{e9}");
    assert_eq!(start_of("a\u{1}\u{1}b", 10, 12), "a\u{1}");
    assert_eq!(start_of("\u{1}", 10, 5), "");
    assert_eq!(start_of("", 0, 0), "");
}

/// The derived views against the code they were released with.
mod released {
    use super::super::views::{LimitsView, ParentLinksView, ReportView};
    use super::*;
    use crate::header_report::ReferenceParent;
    use crate::parentlink::{
        Claim, ClaimVerdict, NotCheckedReason, ParentDisposition, ParentLinkReport,
        ParentLinkStatus, ParentRow,
    };
    use crate::report::Report;
    use serde_json::json;

    /// `Report::to_json` as `core-v0.10.0` built it, from a tree.
    fn released_report(report: &Report) -> String {
        let layers: Vec<serde_json::Value> = report
            .layers
            .iter()
            .map(|l| {
                serde_json::json!({
                    "layer": l.layer.as_str(),
                    "status": l.status.as_str(),
                    "notRunReason": l.not_run_reason.as_ref().map(|r| r.to_string()),
                })
            })
            .collect();
        let diagnostics: Vec<serde_json::Value> = report
            .diagnostics
            .iter()
            .map(|d| {
                serde_json::json!({
                    "severity": d.severity.as_str(),
                    "code": d.code,
                    "rule": d.rule,
                    "layer": d.layer.as_str(),
                    "message": d.message,
                    "headerLine": d.location.header_line,
                    "byteOffset": d.location.byte_offset,
                    "byteLen": d.location.byte_len,
                    "jsonPointer": d.location.json_pointer,
                })
            })
            .collect();
        let value = serde_json::json!({
            "outcome": report.outcome.as_str(),
            "layers": layers,
            "diagnostics": diagnostics,
            "selection": report.selection.as_ref().map(|s| serde_json::json!({
                "headerType": s.header_type, "release": s.release, "schemaFile": s.schema_file,
                "schemaSha256": s.schema_sha256, "rule": s.rule, "draft": s.draft,
            })),
            "checksum": report.checksum.as_ref().map(|c| serde_json::json!({
                "stated": c.stated, "computed": c.computed, "matches": c.matches,
                "coveredBytes": c.covered_bytes,
            })),
            "metadata": report.metadata.as_ref().map(Value::to_json),
            "provenance": {
                "engineVersion": report.provenance.engine_version,
                "abiVersion": report.provenance.abi_version,
                "bundleId": report.provenance.bundle_id,
                "bundleManifestSha256": report.provenance.bundle_manifest_sha256,
                "specCommit": report.provenance.spec_commit,
                "profileId": report.provenance.profile_id,
                "profileSha256": report.provenance.profile_sha256,
            },
        });
        value.to_string()
    }

    /// The parents a claim's verdict names, as `core-v0.10.0`'s C ABI gave them.
    fn released_parents(verdict: &ClaimVerdict) -> Vec<usize> {
        match verdict {
            ClaimVerdict::CheckedPass { parents } => parents.clone(),
            ClaimVerdict::CheckedFail { compared } => compared.clone(),
            ClaimVerdict::NotChecked {
                reason: NotCheckedReason::NoReadableParentOfType { unreadable, .. },
            } => unreadable.clone(),
            ClaimVerdict::NotChecked { .. } => Vec::new(),
        }
    }

    /// `fh_parentlinks_json` as `core-v0.10.0` built it, from a tree.
    fn released_parent_links(report: &ParentLinkReport) -> String {
        let reason = |v: &ClaimVerdict| match v {
            ClaimVerdict::NotChecked { reason } => serde_json::Value::from(match reason {
                NotCheckedReason::NoSuppliedParentOfType { .. } => "no-supplied-parent-of-type",
                NotCheckedReason::NoReadableParentOfType { .. } => "no-readable-parent-of-type",
                NotCheckedReason::IncompleteClaim => "incomplete-claim",
            }),
            _ => serde_json::Value::Null,
        };
        let claims: Vec<serde_json::Value> = report
            .claims
            .iter()
            .map(|c| {
                let parents = released_parents(&c.verdict);
                serde_json::json!({
                    "index": c.index,
                    "header_type": c.header_type,
                    "checksum": c.checksum,
                    "relationship": c.relationship,
                    "verdict": match c.verdict {
                        ClaimVerdict::CheckedPass { .. } => "checked-pass",
                        ClaimVerdict::CheckedFail { .. } => "checked-fail",
                        ClaimVerdict::NotChecked { .. } => "not-checked",
                    },
                    "reason": reason(&c.verdict),
                    "parents": parents,
                })
            })
            .collect();
        let parents: Vec<serde_json::Value> = report
            .parents
            .iter()
            .map(|p| {
                let (code, message) = match &p.disposition {
                    ParentDisposition::Unchecked { code, message } => {
                        (Some(code.as_str()), Some(message.as_str()))
                    }
                    _ => (None, None),
                };
                serde_json::json!({
                    "label": p.label,
                    "disposition": p.disposition.as_str(),
                    "code": code,
                    "message": message,
                    "outcome": p.report.outcome.as_str(),
                })
            })
            .collect();
        let diagnostics: Vec<serde_json::Value> = report
            .diagnostics
            .iter()
            .zip(&report.diagnostic_parents)
            .map(|(d, parent)| {
                serde_json::json!({
                    "severity": d.severity.as_str(),
                    "code": d.code,
                    "rule": d.rule,
                    "message": d.message,
                    "json_pointer": d.location.json_pointer,
                    "parent": parent,
                })
            })
            .collect();
        serde_json::json!({
            "status": report.status.as_str(),
            "require_all": report.require_all,
            "target_outcome": report.target.as_str(),
            "claims": claims,
            "parents": parents,
            "diagnostics": diagnostics,
            "notices": report.notices,
        })
        .to_string()
    }

    /// The derived views keep the bytes they were released with, for every
    /// combination of present and absent members.
    #[test]
    fn derived_views_keep_their_released_bytes() {
        let engine = engine();
        let same = |report: &Report, what: &str| {
            assert_eq!(report.to_json(), released_report(report), "{what}");
            assert_eq!(
                text(&ReportView(report), KeyStyle::Camel),
                report.to_json(),
                "{what}"
            );
            let limits: Vec<Json> = report
                .provenance
                .limits_applied
                .iter()
                .map(|(k, v, r)| json!({"kind": k, "value": v, "raised": r}))
                .collect();
            assert_eq!(
                text(&LimitsView(&report.provenance), KeyStyle::Snake),
                Json::from(limits).to_string(),
                "{what}"
            );
        };
        let good = example();
        let mut odd = engine
            .verify_bytes(Operation::Verify, Container::Fasta, &good)
            .unwrap();
        same(&odd, "a report");
        same(
            &engine
                .verify_bytes(Operation::Verify, Container::Fasta, b">s\nACGT\n")
                .unwrap(),
            "no header",
        );
        let bad = engine
            .verify_bytes(
                Operation::Validate,
                Container::MetadataJson,
                b"{\"a_b\":1e3",
            )
            .unwrap();
        assert!(!bad.diagnostics.is_empty());
        same(&bad, "bad JSON");
        odd.checksum.as_mut().unwrap().matches = None;
        odd.checksum.as_mut().unwrap().computed = None;
        odd.metadata = Some(Value::Object(vec![(
            "a_b\"\n".into(),
            Value::String("\u{1}\u{2028}é".into()),
        )]));
        same(&odd, "absent members and odd text");

        let claim = |verdict, relationship: Option<&str>, stated: &str| Claim {
            index: 3,
            header_type: stated.into(),
            checksum: stated.into(),
            relationship: relationship.map(Into::into),
            verdict,
        };
        let row = |disposition| ParentRow {
            label: "p\"\u{1}".into(),
            disposition,
            report: odd.clone(),
            reference: ReferenceParent::Unread {
                reason: "r".into(),
                reason_exact: true,
            },
        };
        let mut diagnostic = bad.diagnostics[0].clone();
        diagnostic.rule = None;
        diagnostic.location.json_pointer = None;
        let mut located = diagnostic.clone();
        located.rule = Some("R1");
        located.location.json_pointer = Some("/a_b/0".into());
        let report = ParentLinkReport {
            status: ParentLinkStatus::Fail,
            require_all: true,
            claims: vec![
                claim(
                    ClaimVerdict::CheckedPass {
                        parents: vec![0, 2],
                    },
                    Some("r_s"),
                    "FHR",
                ),
                claim(ClaimVerdict::CheckedFail { compared: vec![1] }, None, "x"),
                claim(
                    ClaimVerdict::NotChecked {
                        reason: NotCheckedReason::NoSuppliedParentOfType {
                            header_type: "FHR".into(),
                        },
                    },
                    None,
                    "x",
                ),
                claim(
                    ClaimVerdict::NotChecked {
                        reason: NotCheckedReason::NoReadableParentOfType {
                            header_type: "FHR".into(),
                            unreadable: vec![4],
                        },
                    },
                    None,
                    "x",
                ),
                claim(
                    ClaimVerdict::NotChecked {
                        reason: NotCheckedReason::IncompleteClaim,
                    },
                    None,
                    "",
                ),
            ],
            parents: vec![
                row(ParentDisposition::RecordedMatch),
                row(ParentDisposition::NotRecorded),
                row(ParentDisposition::ComparedNoMatch),
                row(ParentDisposition::Unchecked {
                    code: "C.x".into(),
                    message: "m\t".into(),
                }),
            ],
            target: odd.outcome,
            target_report: odd.clone(),
            diagnostics: vec![diagnostic, located],
            diagnostic_parents: vec![None, Some(1)],
            notices: vec!["a notice", "b"],
        };
        let view = text(&ParentLinksView(&report), KeyStyle::Snake);
        assert_eq!(view, released_parent_links(&report));
        assert!(view.contains(r#""header_type":"","checksum":"""#), "{view}");
    }
}
