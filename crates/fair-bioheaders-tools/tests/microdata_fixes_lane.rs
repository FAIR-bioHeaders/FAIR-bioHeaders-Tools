// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Demonstrations + regressions for the six corrective items recorded on
//! Tools #244 (comment 7317604886) from the round-3 reviews of PR #250.
//! Each behaviour below was measured against the current main FIRST; the
//! assertions encode the reference-parallel target behaviour.

use fair_bioheaders_tools::microdata::{
    Contract, ErrorKind, Family, Limits, read_article_record, write_scope,
};
use fair_bioheaders_tools::value::Value;
use serde_json::json;
use std::collections::HashMap;
use std::sync::OnceLock;

const ITEM: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json";
const FHT_ITEM: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fht.json";

fn schema() -> &'static serde_json::Value {
    static S: OnceLock<serde_json::Value> = OnceLock::new();
    S.get_or_init(|| {
        json!({
            "type": "object",
            "properties": {
                "schema": {"type": "string"},
                "name": {"type": "string"},
                "contigCount": {"type": "integer"},
                "mix": {"anyOf": [{"type": "integer"}, {}]},
            },
        })
    })
}

fn contract() -> Contract<'static> {
    Contract {
        current: schema(),
        releases: HashMap::new(),
    }
}

fn scalar_html(inner: &str) -> String {
    format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{ITEM}</span>{inner}</span>"
    )
}

fn name_value(html: &str) -> Value {
    let parsed =
        read_article_record(html, Family::Fhr, &contract(), &Limits::default()).expect("read");
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    items
        .iter()
        .find(|(k, _)| k == "name")
        .map(|(_, v)| v.clone())
        .unwrap()
}

// item 1: V6 untyped decimal forms -------------------------------------------------

#[test]
fn untyped_decimal_one_forms_select_v6() {
    let current: serde_json::Value = serde_json::from_slice(
        fair_bioheaders_tools_bundles::schema("fhr-2.1.json").expect("current schema"),
    )
    .expect("json");
    let legacy: serde_json::Value = serde_json::from_slice(
        fair_bioheaders_tools_bundles::schema("fhr-1.json").expect("legacy schema"),
    )
    .expect("json");
    let contract = Contract {
        current: &current,
        releases: HashMap::from([("v0.3.1", &legacy)]),
    };
    for text in ["1", "1.0", "1e0"] {
        let html = format!(
            "<span itemscope itemtype=\"{ITEM}\">\
             <span itemprop=\"schema\">{ITEM}</span>\
             <span itemprop=\"schemaVersion\">{text}</span>\
             <span itemprop=\"genome\">Prosapia</span></span>"
        );
        let parsed =
            read_article_record(&html, Family::Fhr, &contract, &Limits::default()).expect("read");
        assert_eq!(
            parsed.contract, "v0.3.1",
            "untyped {text} must bind V6 like the reference"
        );
    }
}

// item 2: entity decoding parity with the reference html.unescape -------------------

#[test]
fn named_references_follow_the_full_html5_table() {
    // Measured against the pinned oracle environment's html.unescape:
    // &gtcc; -> U+2AA7, &copy; -> U+00A9, &notin; -> U+2209,
    // &ampere; -> '&' + "ere;" (longest prefix), legacy names decode
    // WITHOUT a semicolon (&copy b -> U+00A9 b), &apos stays literal
    // without a semicolon, unknown sequences stay literal.
    let cases: &[(&str, &str)] = &[
        ("&gtcc;", "\u{2aa7}"),
        ("&copy;", "\u{00a9}"),
        ("a &copy b", "a \u{00a9} b"),
        ("a &apos b", "a &apos b"),
        ("&notin;", "\u{2209}"),
        ("&ampere;", "&ere;"),
        ("bar &notit; x", "bar \u{00ac}it; x"),
        ("&bogussomething;", "&bogussomething;"),
        ("&ampx", "&x"),
    ];
    for (input, want) in cases {
        let html = scalar_html(&format!(
            "<span itemprop=\"name\">{}</span>",
            escape_raw(input)
        ));
        assert_eq!(
            name_value(&html),
            Value::String((*want).to_string()),
            "entity parity for {input:?}"
        );
    }
}

fn escape_raw(text: &str) -> String {
    // The probe inputs are raw text as a browser source would carry them;
    // '<' and '>' are absent so only '&' matters and must stay literal.
    text.to_string()
}

#[test]
fn numeric_references_follow_the_reference_rules() {
    let cases: &[(&str, &str)] = &[
        ("&#9999999999999999999999999999999999999999;", "\u{fffd}"),
        ("&#1;", ""),
        ("&#xFFFF;", ""),
        ("&#x0;", "\u{fffd}"),
        ("&#128;", "\u{20ac}"),
        ("&#129;", "\u{0081}"),
        ("&#xD800;", "\u{fffd}"),
    ];
    for (input, want) in cases {
        let html = scalar_html(&format!("<span itemprop=\"name\">{input}</span>"));
        assert_eq!(
            name_value(&html),
            Value::String((*want).to_string()),
            "numeric parity for {input:?}"
        );
    }
}

#[test]
fn entities_decode_inside_attribute_values_too() {
    // html.parser unescapes attribute values with the same table: a
    // meta-content property carrying a legacy no-semicolon reference reads
    // decoded, and CR survives only through &#13; (parity with the writer).
    let html = scalar_html("<span itemprop=\"name\" data-fhr-type=\"string\">a&copyb&#13;c</span>");
    assert_eq!(name_value(&html), Value::String("a\u{00a9}b\rc".into()));
    let meta = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{ITEM}</span>\
         <meta itemprop=\"name\" content=\"x&ampy\"></span>"
    );
    assert_eq!(name_value(&meta), Value::String("x&y".into()));
}

// item 3: duplicate scalar schema selectors ----------------------------------------

#[test]
fn duplicate_schema_properties_fail_closed() {
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\">\
         <span itemprop=\"schema\">{ITEM}</span>\
         <span itemprop=\"schema\">https://example.org/other</span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("ambiguous selector");
    assert_eq!(error.kind, ErrorKind::Invalid, "{error}");
    assert!(error.message.contains("repeated schema"), "{error}");
}

// item 4: writer/read consistency for FHT ------------------------------------------

#[test]
fn writer_refuses_fht_itemtypes_while_reads_are_gated() {
    let rec = Value::Object(vec![(
        "schema".into(),
        Value::String("https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fht.json".into()),
    )]);
    let error = write_scope(&rec, FHT_ITEM)
        .expect_err("writer must not emit scopes the shared reader refuses");
    assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
    assert!(error.message.contains("gated"), "{error}");
}

// item 5: nested-array depth accounting --------------------------------------------

#[test]
fn deeply_nested_arrays_hit_the_hard_cap() {
    // Round-3-B reported 520 nested arrays bypassing the walk cap pre-7eea19c;
    // re-verified against current main here. 600 levels must be Limit.
    let levels = 600;
    let mut inner = String::from("<span itemprop=\"item\" data-fhr-type=\"string\">leaf</span>");
    for _ in 0..levels {
        inner = format!("<span itemprop=\"item\" data-fhr-type=\"array\">{inner}</span>");
    }
    let html = scalar_html(&format!(
        "<span itemprop=\"name\" data-fhr-type=\"array\">{inner}</span>"
    ));
    let lifted = Limits {
        max_depth: 100_000,
        max_document_depth: 200_000,
        ..Limits::default()
    };
    let error = match read_article_record(&html, Family::Fhr, &contract(), &lifted) {
        Ok(_) => panic!("600 nested arrays must hit the hard cap"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
}

// item 6: documentation and the flat-anyOf exercise --------------------------------

#[test]
fn flat_anyof_alternatives_are_actually_read() {
    // The round-2 test constructed `wide` but never read it; this document
    // exercises a flat 512-alternative anyOf through extraction.
    let mut branches = Vec::new();
    for _ in 0..512 {
        branches.push(json!({"type": "string"}));
    }
    let schema = json!({
        "type": "object",
        "properties": {
            "schema": {"type": "string"},
            "name": {"anyOf": branches},
        },
    });
    let contract = Contract {
        current: &schema,
        releases: HashMap::new(),
    };
    let html = scalar_html("<span itemprop=\"name\">wide read</span>");
    let parsed = read_article_record(&html, Family::Fhr, &contract, &Limits::default())
        .expect("flat 512 alternatives read as one type");
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    assert_eq!(
        items
            .iter()
            .find(|(k, _)| k == "name")
            .map(|(_, v)| v)
            .unwrap(),
        &Value::String("wide read".into())
    );
}

#[test]
fn precision_bound_says_precision_not_json() {
    let zeros = "0".repeat(5000);
    let html = scalar_html(&format!(
        "<span itemprop=\"contigCount\" data-fhr-type=\"number\">1.{zeros}</span>"
    ));
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("precision bound");
    assert!(
        error.message.contains("precision") || error.message.contains("exponent"),
        "message must name the real reason: {error}"
    );
}

/// Provenance of the committed differential corpus
/// (`tests/corpus/entity_parity.jsonl`). The file is deterministic output
/// of `crates/fair-bioheaders-tools/tools/gen_entity_corpus.py` (fixed
/// seeds) run under the pinned oracle interpreter CPython 3.13.16; its
/// expected values are `html.unescape` results, i.e. CPython PSF-2.0
/// table data shipped with attribution
/// (`licenses/CPYTHON-3.13.16-LICENSE.txt`). REGENERATION RULE: line
/// count and SHA-256 are part of this file's acceptance contract — a
/// regenerated corpus must land with BOTH constants updated in the same
/// commit (PR #255 review, finding 2).
const CORPUS_SHA256: &str = "a00e7f353e79275cddf2dad8ca16e9b8b749dabb4dca94f7d1893c8db7ae2c7c";
const CORPUS_VECTORS: usize = 11_953;

/// Digest-only provenance layer, split out so the negative controls can
/// show the completeness layer fails on its own, not only via the digest.
fn corpus_provenance(bytes: &[u8]) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(bytes));
    if digest != CORPUS_SHA256 {
        return Err(format!(
            "corpus digest {digest} is not the pinned {CORPUS_SHA256}"
        ));
    }
    Ok(())
}

/// Completeness + parity layer: EXACT vector count (not a lower bound)
/// and full decode parity through the production reader path.
fn corpus_completeness_and_parity(bytes: &[u8]) -> Result<usize, String> {
    let mut first_bad: Vec<String> = Vec::new();
    let mut checked = 0usize;
    for line in std::str::from_utf8(bytes)
        .map_err(|e| format!("corpus is not UTF-8: {e}"))?
        .lines()
    {
        let Ok(vector) = serde_json::from_str::<HashMap<String, String>>(line) else {
            return Err(format!("corpus line is not a JSON object: {line}"));
        };
        let (input, expected) = (&vector["i"], &vector["o"]);
        let html = scalar_html(&format!(
            "<span itemprop=\"name\" data-fhr-type=\"string\">{input}</span>"
        ));
        match name_value(&html) {
            Value::String(text) if &text == expected => {}
            other => first_bad.push(format!("{input:?}: got {other:?}, want {expected:?}")),
        }
        checked += 1;
        if first_bad.len() >= 5 {
            break;
        }
    }
    if !first_bad.is_empty() {
        return Err(format!("parity failures:\n{}", first_bad.join("\n")));
    }
    if checked != CORPUS_VECTORS {
        return Err(format!(
            "corpus holds {checked} vectors but acceptance requires exactly {CORPUS_VECTORS}"
        ));
    }
    Ok(checked)
}

fn corpus_bytes() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/entity_parity.jsonl"
    );
    std::fs::read(path).expect("corpus committed with the lane")
}

#[test]
fn full_corpus_decodes_exactly_like_the_reference_unescape() {
    // Item 2's hard evidence, under exact provenance: pinned SHA-256,
    // exact vector count, and every vector decoded identically to
    // `html.unescape` through the reader path production uses.
    // Tab/LF/FF-producing and whitespace-boundary vectors are excluded at
    // generation time because the reader's text handling, not the decoder,
    // defines them; those boundaries are asserted by the hand-written
    // vectors above.
    let bytes = corpus_bytes();
    corpus_provenance(&bytes).expect("corpus provenance");
    let checked = corpus_completeness_and_parity(&bytes).expect("corpus parity");
    assert_eq!(checked, CORPUS_VECTORS);
}

#[test]
fn dropping_any_required_vector_fails_corpus_acceptance() {
    // Negative control demanded by the review: removing ONE named-table
    // vector (the item-2 repro `&gtcc;`) must fail acceptance — at both
    // the provenance layer (digest) AND the completeness layer (exact
    // count), so a future regeneration cannot hide the deletion even with
    // a refreshed digest constant... until the constant itself is
    // deliberately changed in review, which is the documented contract.
    let bytes = corpus_bytes();
    let original = std::str::from_utf8(&bytes).expect("utf-8");
    // Match the exact `i` field, not a substring: "&gtcc;z" is a
    // different required vector and must survive this control.
    let required = "\"i\": \"&gtcc;\"";
    let kept: Vec<&str> = original.lines().filter(|l| !l.contains(required)).collect();
    assert_eq!(
        kept.len(),
        CORPUS_VECTORS - 1,
        "the control must remove exactly the one intended vector"
    );
    let tampered = {
        let mut v = kept.join("\n");
        v.push('\n');
        v.into_bytes()
    };
    assert!(
        corpus_provenance(&tampered).is_err(),
        "digest guard must reject a corpus missing a required vector"
    );
    let err = corpus_completeness_and_parity(&tampered)
        .expect_err("count guard must reject a corpus missing a required vector");
    assert!(err.contains("11952"), "count error expected, got: {err}");
}

#[test]
fn truncating_the_corpus_tail_fails_corpus_acceptance() {
    // Negative control for silent truncation: cutting the final vectors
    // off the file must fail both layers.
    let bytes = corpus_bytes();
    let mut lines: Vec<&str> = std::str::from_utf8(&bytes)
        .expect("utf-8")
        .lines()
        .collect();
    let removed: Vec<String> = lines
        .drain((lines.len() - 40)..)
        .map(str::to_string)
        .collect();
    assert_eq!(removed.len(), 40);
    let tampered = {
        let mut v = lines.join("\n");
        v.push('\n');
        v.into_bytes()
    };
    assert!(corpus_provenance(&tampered).is_err());
    let err =
        corpus_completeness_and_parity(&tampered).expect_err("truncation must fail acceptance");
    assert!(err.contains("11913"), "count error expected, got: {err}");
}
