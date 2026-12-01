// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Microdata lane tests (Tools #244 slice 1): native round trips, failure
//! classes, escaping, scope binding and parser resource limits.

use fair_bioheaders_tools::microdata::{
    Contract, ErrorKind, Family, Limits, SelfClosing, check_representable, document_families,
    escape, parse, read_article_record, write_scope,
};
use fair_bioheaders_tools::value::{Number, Value};
use fair_bioheaders_tools::{Engine, MicrodataErrorKind};
use serde_json::json;
use std::collections::HashMap;
use std::sync::OnceLock;

fn schema() -> &'static serde_json::Value {
    static S: OnceLock<serde_json::Value> = OnceLock::new();
    S.get_or_init(|| {
        json!({
            "type": "object",
            "properties": {
                "schema": {"type": "string"},
                "name": {"type": "string"},
                "contigCount": {"type": "integer"},
                "lvalue": {"type": ["number", "string"]},
                "remark": {"anyOf": [{"type": "string"}, {"type": "null"}]},
                "flagged": {"type": "boolean"},
                "tags": {"type": "array", "items": {"type": "string"}},
                "counts": {"type": "array", "items": {"type": "integer"}},
                "taxon": {
                    "type": "object",
                    "properties": {
                        "scientificName": {"type": "string"},
                        "taxId": {"type": "integer"},
                    },
                },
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

const ITEM: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json";
const SCHEMA_URL: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json";

fn record() -> Value {
    Value::Object(vec![
        ("schema".into(), Value::String(SCHEMA_URL.into())),
        ("name".into(), Value::String("Prosapia genome".into())),
        (
            "contigCount".into(),
            Value::Number(Number::parse_json("5231").unwrap()),
        ),
        (
            "tags".into(),
            Value::Array(vec![
                Value::String("INSDC:mirror".into()),
                Value::String("x-ray".into()),
            ]),
        ),
        ("remark".into(), Value::Null),
        ("flagged".into(), Value::Bool(true)),
        (
            "taxon".into(),
            Value::Object(vec![
                (
                    "scientificName".into(),
                    Value::String("Prosapia teaprobius".into()),
                ),
                (
                    "taxId".into(),
                    Value::Number(Number::parse_json("1838351").unwrap()),
                ),
            ]),
        ),
    ])
}

#[test]
fn round_trip_preserves_types_order_and_lexemes() {
    let html = write_scope(&record(), ITEM).expect("write");
    let parsed = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect("round trip reads back");
    assert_eq!(parsed.family, Family::Fhr);
    assert_eq!(parsed.contract, "main");
    assert_eq!(
        parsed.value,
        record(),
        "semantic equality of the exact value tree"
    );
    // Lexeme identity specifically: numbers came back with source text.
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    let Value::Number(n) = &items[2].1 else {
        panic!("number")
    };
    assert_eq!(n.lexeme(), "5231");
}

#[test]
fn escaping_round_trips_markup_and_control_characters() {
    let mut pairs = vec![
        ("a & b < c > d \"e\"", "ampersand, angle brackets, quotes"),
        ("line1\r\nline2", "CRLF (CR must arrive as &#13;)"),
        ("tab\there", "tab is legal raw"),
        ("\u{a0}nbsp", "non-breaking space via entity or raw"),
    ];
    for (text, why) in pairs.drain(..) {
        let rec = Value::Object(vec![
            ("schema".into(), Value::String(SCHEMA_URL.into())),
            ("name".into(), Value::String(text.to_string())),
        ]);
        let html = write_scope(&rec, ITEM).unwrap_or_else(|e| panic!("write {why}: {e}"));
        let back = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
            .unwrap_or_else(|e| panic!("read {why}: {e}"));
        let Value::Object(items) = &back.value else {
            panic!("object")
        };
        let got = items
            .iter()
            .find(|(k, _)| k == "name")
            .map(|(_, v)| v.clone());
        assert_eq!(got, Some(Value::String(text.to_string())), "{why}");
    }
}

#[test]
fn itemref_is_refused_structurally() {
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span id=\"extra\" itemref=\"x\"></span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("itemref must fail closed");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(error.message.contains("itemref"), "{error}");
}

#[test]
fn inert_subtrees_never_contribute_metadata() {
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <script>var p = '<span itemprop=\"name\">evil</span>'; document.write(p);</script>\
         <template><span itemprop=\"name\">cloned</span></template>\
         <span itemprop=\"name\">Real</span></span>"
    );
    let parsed =
        read_article_record(&html, Family::Fhr, &contract(), &Limits::default()).expect("read");
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    let names: Vec<&Value> = items
        .iter()
        .filter(|(k, _)| k == "name")
        .map(|(_, v)| v)
        .collect();
    assert_eq!(names.len(), 1, "only the real property survives");
    assert_eq!(names[0], &Value::String("Real".into()));
}

#[test]
fn script_raw_text_cannot_break_out_of_inert_content() {
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <div><script>const s = '</div><span itemprop=\"name\">evil</span>';</script></div>\
         <span itemprop=\"name\">Real</span></span>"
    );
    let parsed =
        read_article_record(&html, Family::Fhr, &contract(), &Limits::default()).expect("read");
    let Value::Object(items) = parsed.value else {
        panic!("object")
    };
    let names: Vec<_> = items
        .iter()
        .filter(|(key, _)| key == "name")
        .map(|(_, value)| value)
        .collect();
    assert_eq!(names, [&Value::String("Real".into())]);
}

#[test]
fn numeric_references_follow_html_zero_and_c1_rules() {
    for (reference, expected) in [
        ("&#x0;", "\u{fffd}"),
        ("&#x0000;", "\u{fffd}"),
        ("&#xx41;", "&#xx41;"),
        ("&#128;", "€"),
        ("&#x80;", "€"),
        ("&#129;", "\u{81}"),
    ] {
        let html = format!(
            "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
             <span itemprop=\"name\">{reference}</span></span>"
        );
        let parsed =
            read_article_record(&html, Family::Fhr, &contract(), &Limits::default()).expect("read");
        let Value::Object(items) = parsed.value else {
            panic!("object")
        };
        assert!(
            items.contains(&("name".into(), Value::String(expected.into()))),
            "{reference}"
        );
    }
}

#[test]
fn missing_or_ambiguous_scope_fails_closed() {
    let none = "<p>no metadata here</p>";
    let error = read_article_record(none, Family::Fhr, &contract(), &Limits::default())
        .expect_err("absent scope must fail");
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert!(error.message.contains("exactly one"), "{error}");

    let dup = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span></span>\
         <span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span></span>"
    );
    let error = read_article_record(&dup, Family::Fhr, &contract(), &Limits::default())
        .expect_err("two scopes are ambiguous");
    assert!(error.message.contains("found 2"), "{error}");
}

#[test]
fn incomplete_required_structure_produces_diagnostics() {
    // No schema property: the contract cannot be bound; fail before extract.
    let html =
        format!("<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"name\">x</span></span>");
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("no schema");
    assert!(error.message.contains("no schema property"), "{error}");

    // Unknown datatype token.
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"name\" data-fhr-type=\"frobnicate\">x</span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("unknown datatype");
    assert_eq!(error.kind, ErrorKind::Unsupported);

    // Typed integer payload that is not JSON.
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"contigCount\" data-fhr-type=\"integer\">5,231</span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("bad int");
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert!(error.message.contains("not JSON"), "{error}");

    // Array container with stray text.
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"tags\" data-fhr-type=\"array\">oops<span itemprop=\"item\">t</span></span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("stray text");
    assert!(error.message.contains("stray text"), "{error}");

    // Object without itemscope.
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"taxon\" data-fhr-type=\"object\"></span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("no itemscope");
    assert!(
        error.message.contains("object without itemscope"),
        "{error}"
    );
}

#[test]
fn unclosed_scope_is_invalid() {
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("unclosed");
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert!(error.message.contains("not closed"), "{error}");
}

#[test]
fn mixed_families_are_refused() {
    let fhp = "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhp.json";
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span></span>\
         <span itemscope itemtype=\"{fhp}\"><span itemprop=\"schema\">{fhp}</span></span>"
    );
    let families = document_families(&html, &Limits::default()).expect_err("mixed");
    assert_eq!(families.kind, ErrorKind::Unsupported);
    assert!(families.message.contains("mixed-family"), "{families}");
}

#[test]
fn repeated_scalar_properties_fold_to_lists() {
    // M4: two plain properties with the same name read back as an array.
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"name\">one</span><span itemprop=\"name\">two</span></span>"
    );
    let parsed =
        read_article_record(&html, Family::Fhr, &contract(), &Limits::default()).expect("read");
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    let name = items
        .iter()
        .find(|(k, _)| k == "name")
        .map(|(_, v)| v)
        .unwrap();
    assert_eq!(
        name,
        &Value::Array(vec![
            Value::String("one".into()),
            Value::String("two".into())
        ]),
        "M4 flat list"
    );
}

#[test]
fn first_repeated_attribute_wins_and_nul_becomes_replacement() {
    let tree = parse(
        "<span itemscope itemscope=\"x\" itemtype=\"a\" itemtype=\"b\"></span>",
        SelfClosing::Legacy,
        &Limits::default(),
    )
    .expect("parse");
    let scopes = tree.scopes();
    assert_eq!(scopes.len(), 1);
    // R9: first itemtype applies; second is dropped.
    let html = "<span itemscope itemtype=\"https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json\u{0}garbage\"></span>";
    let tree = parse(html, SelfClosing::Legacy, &Limits::default()).expect("parse");
    let scope = tree.scopes()[0];
    assert!(
        tree.itemtypes(scope)[0].ends_with("\u{fffd}garbage"),
        "NUL in attr reads U+FFFD"
    );
}

#[test]
fn depth_and_size_limits_report_as_limit() {
    let deep = format!(
        "<span itemscope itemtype=\"{ITEM}\">{}{}</span>",
        "<b>".repeat(130),
        ""
    );
    let error = read_article_record(&deep, Family::Fhr, &contract(), &Limits::default())
        .expect_err("depth");
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");

    let tight = Limits {
        max_html_chars: 64,
        ..Limits::default()
    };
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\">{}</span>",
        "x".repeat(500)
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &tight).expect_err("size");
    assert_eq!(error.kind, ErrorKind::Limit);
}

#[test]
fn writer_refuses_values_that_cannot_round_trip() {
    // NUL text (reference message parity).
    let rec = Value::Object(vec![("name".into(), Value::String("a\u{0}b".into()))]);
    let error = write_scope(&rec, ITEM).expect_err("NUL refused");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(
        error
            .message
            .contains("retain the original JSON or YAML record"),
        "{error}"
    );

    // A YAML-hex lexeme has no JSON payload form.
    let hex = Value::Object(vec![(
        "contigCount".into(),
        Value::Number(Number::parse_int("0x10").unwrap()),
    )]);
    let error = check_representable(&hex, "$").expect_err("hex lexeme refused");
    assert!(error.message.contains("not JSON"), "{error}");

    // Property names with whitespace would split into other properties.
    let bad = Value::Object(vec![("two words".into(), Value::Bool(true))]);
    let error = check_representable(&bad, "$").expect_err("name split");
    assert!(error.message.contains("ASCII whitespace"), "{error}");
}

#[test]
fn escape_matches_the_reference_policy() {
    assert_eq!(
        escape("a&b<c>d\"e", true).unwrap(),
        "a&amp;b&lt;c&gt;d&quot;e"
    );
    assert_eq!(escape("a&b<c>d\"e", false).unwrap(), "a&amp;b&lt;c&gt;d\"e");
    assert_eq!(escape("x\ry", true).unwrap(), "x&#13;y");
    assert!(escape("x\u{0}y", true).is_err());
}

#[test]
fn self_closing_policy_differences_are_explicit() {
    let doc = format!(
        "<span itemscope itemtype=\"{ITEM}\" /><span itemprop=\"schema\">{SCHEMA_URL}</span></span>"
    );
    // Legacy: the self-closed span is an empty scope; the property is outside.
    let legacy = parse(&doc, SelfClosing::Legacy, &Limits::default()).expect("legacy");
    assert_eq!(legacy.scopes().len(), 1);
    assert!(legacy.unclosed_scopes().is_empty());
    // Html: the slash does not close it; the scope absorbs the following span.
    let html = parse(&doc, SelfClosing::Html, &Limits::default()).expect("html");
    assert_eq!(html.scopes().len(), 1);
    let scope = html.scopes()[0];
    let kids = html.element_children(scope);
    assert_eq!(
        kids.len(),
        1,
        "under HTML rules the schema span is inside the item"
    );
}

#[test]
fn extension_fields_cannot_enter_through_microdata() {
    // M5: `x-` top-level properties are refused on read (they are not schema
    // properties, so they survive extraction and must be rejected).
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"x-note\" data-fhr-type=\"string\">sneak</span></span>"
    );
    let error =
        read_article_record(&html, Family::Fhr, &contract(), &Limits::default()).expect_err("M5");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(error.message.contains("extension fields"), "{error}");
}

#[test]
fn writer_refuses_extension_fields_before_emitting_scope() {
    let rec = Value::Object(vec![
        ("schema".into(), Value::String(SCHEMA_URL.into())),
        ("x-note".into(), Value::String("note".into())),
    ]);
    let error = write_scope(&rec, ITEM).expect_err("M5");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(error.message.contains("extension fields"), "{error}");
}

#[test]
fn fht_reads_are_routed_to_their_own_binding_port() {
    // FHT stays recognized for discovery (mixed-family failure below), but
    // its READ path is the dedicated fht_microdata.py port, not this shared
    // mechanism (re-review 6134113795 findings 2 and 7).
    let shared_raw = "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fht.json";
    let shared_w3 = "https://w3id.org/fair-bioheaders/fht/v0.8.0";
    for itemtype in [shared_raw, shared_w3] {
        let html = format!(
            "<span itemscope itemtype=\"{itemtype}\"><span itemprop=\"schema\">{itemtype}</span></span>"
        );
        let error = read_article_record(&html, Family::Fht, &contract(), &Limits::default())
            .expect_err("FHT reads must route to the dedicated port");
        assert_eq!(error.kind, ErrorKind::Unsupported, "{itemtype}: {error}");
        assert!(error.message.contains("fht_microdata"), "{error}");
    }
    // Discovery still recognizes FHT for the mixed-family rule.
    let mixed = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span></span>\
         <span itemscope itemtype=\"{shared_w3}\"></span>"
    );
    let error = document_families(&mixed, &Limits::default()).expect_err("mixed");
    assert!(
        error.message.contains("FHT") && error.message.contains("FHR"),
        "{error}"
    );
}

#[test]
fn bundled_fhr_schema_definitions_resolve_during_round_trip() {
    let root: serde_json::Value = serde_json::from_slice(
        fair_bioheaders_tools_bundles::schema("fhr-2.1.json").expect("bundled schema"),
    )
    .expect("schema JSON");
    let item = "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json";
    let contract = Contract {
        current: &root,
        releases: HashMap::new(),
    };
    let record = Value::Object(vec![
        ("schema".into(), Value::String(item.into())),
        ("checksum".into(), Value::String("abc".into())),
    ]);
    let html = write_scope(&record, item).expect("write");
    let parsed =
        read_article_record(&html, Family::Fhr, &contract, &Limits::default()).expect("read");
    assert_eq!(parsed.contract, "main");
    assert_eq!(parsed.value, record);
    assert!(matches!(
        parsed.value.get("checksum"),
        Some(Value::String(value)) if value == "abc"
    ));
}

#[test]
fn record_aware_fhr_selection_uses_v6_and_preserves_warning() {
    let current: serde_json::Value = serde_json::from_slice(
        fair_bioheaders_tools_bundles::schema("fhr-2.1.json").expect("current schema"),
    )
    .expect("current schema JSON");
    let legacy: serde_json::Value = serde_json::from_slice(
        fair_bioheaders_tools_bundles::schema("fhr-1.json").expect("legacy schema"),
    )
    .expect("legacy schema JSON");
    let contract = Contract {
        current: &current,
        releases: HashMap::from([("v0.3.1", &legacy)]),
    };
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\">\
         <span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"schemaVersion\" data-fhr-type=\"integer\">1</span>\
         <span itemprop=\"genome\">Prosapia</span></span>"
    );
    let parsed =
        read_article_record(&html, Family::Fhr, &contract, &Limits::default()).expect("read");
    assert_eq!(parsed.contract, "v0.3.1");
    assert!(
        parsed
            .warnings
            .iter()
            .any(|(_, warning)| warning.contains("schemaVersion 1"))
    );
}

#[test]
fn engine_microdata_methods_preserve_failure_kinds() {
    let engine = Engine::new().expect("engine");
    let contract = contract();
    let limits = Limits {
        max_html_chars: 0,
        ..Limits::default()
    };
    let error = engine
        .microdata_read("x", Family::Fhr, &contract, &limits)
        .expect_err("input limit");
    assert_eq!(error.kind, MicrodataErrorKind::Limit);

    let error = engine
        .microdata_read("<p></p>", Family::Fhr, &contract, &Limits::default())
        .expect_err("missing scope");
    assert_eq!(error.kind, MicrodataErrorKind::Invalid);

    let unsupported = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">latest</span></span>"
    );
    let error = engine
        .microdata_read(&unsupported, Family::Fhr, &contract, &Limits::default())
        .expect_err("unsupported schema");
    assert_eq!(error.kind, MicrodataErrorKind::Unsupported);

    let record = Value::Object(vec![("x-note".into(), Value::String("n".into()))]);
    let error = engine
        .microdata_write(&record, ITEM)
        .expect_err("extension field");
    assert_eq!(error.kind, MicrodataErrorKind::Unsupported);
}

#[test]
fn contract_selection_is_explicit_and_release_bound() {
    // A future release reference without a supplied root fails closed.
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">\
         https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/v9.9.9/fhr.json\
         </span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("unknown release");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(error.message.contains("v9.9.9"), "{error}");

    // An unqualified non-URL selection is rejected before extraction.
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">latest</span></span>"
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("bad ref");
    assert!(error.message.contains("schema selection"), "{error}");
}

/// Writer/reader parity against the accepted Python mechanism: the corpus
/// below was generated **out of repository** by running `bioheaders._microdata`
/// from Tools-Python `d104742` once and committed as DATA (no Python executes
/// in Rust CI lanes; reference identity is recorded in the file).
#[test]
fn parity_vectors_match_the_accepted_reference() {
    let raw = include_str!("corpus/microdata-parity.json");
    let corpus: serde_json::Value = serde_json::from_str(raw).expect("corpus parses");
    assert_eq!(
        corpus["oracle"]["commit"].as_str().unwrap(),
        "d104742ebc27a5c90061e571e6de8f4120b5561c",
        "oracle identity"
    );
    let cases = corpus["cases"].as_array().unwrap();
    assert!(cases.len() >= 6, "the corpus shrank: {}", cases.len());
    let mut schema_json: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    for (k, v) in schema().as_object().unwrap() {
        schema_json.insert(k.clone(), v.clone());
    }
    for case in cases {
        let why = case["why"].as_str().unwrap();
        let mine;
        if case["writer"].as_bool().unwrap_or(true) {
            // Writer parity: our write_scope reproduces the reference markup
            // byte for byte from the same record.
            let record = to_value(&case["record"]);
            mine = write_scope(&record, ITEM).unwrap_or_else(|e| panic!("write {why}: {e}"));
            assert_eq!(
                mine,
                case["html"].as_str().unwrap(),
                "writer parity for {why}"
            );
        } else {
            mine = case["html"].as_str().unwrap().to_string();
        }
        // Reader parity: the reference-extracted record equals our read.
        let parsed = read_article_record(&mine, Family::Fhr, &contract(), &Limits::default())
            .unwrap_or_else(|e| panic!("read {why}: {e}"));
        let expected = to_value(&case["back"]);
        assert_eq!(parsed.value, expected, "reader parity for {why}");
    }
}

/// Convert JSON (from the committed corpus) to the exact-value tree, keeping
/// integer lexemes exactly as the oracle wrote them.
fn to_value(json: &serde_json::Value) -> Value {
    match json {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            let text = n.to_string();
            match Number::parse_json(&text) {
                Ok(number) => Value::Number(number),
                Err(_) => panic!("corpus lexeme {text} is not JSON"),
            }
        }
        serde_json::Value::String(s) => Value::String(s.clone()),
        serde_json::Value::Array(items) => Value::Array(items.iter().map(to_value).collect()),
        serde_json::Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| (k.clone(), to_value(v)))
                .collect(),
        ),
    }
}

// ------------------------------------- regression tests, review round 1
// ------------------------------------- (both cross-family reviews, at 31ef844)

fn scalar_html(inner: &str) -> String {
    format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>{inner}</span>"
    )
}

fn read_scalar(html: &str) -> Value {
    let parsed = read_article_record(html, Family::Fhr, &contract(), &Limits::default()).unwrap();
    let Value::Object(items) = parsed.value else {
        panic!("object")
    };
    items
        .into_iter()
        .find(|(k, _)| k == "name")
        .map(|(_, v)| v)
        .unwrap()
}

#[test]
fn entity_decoding_is_linear_time() {
    // Review P1: the first-cut decoder copied the suffix per '&'. 200 KB of
    // writer-escaped ampersands must read back quickly even unoptimized.
    let heavy = "&".repeat(100_000);
    let rec = Value::Object(vec![
        ("schema".into(), Value::String(SCHEMA_URL.into())),
        ("name".into(), Value::String(heavy.clone())),
    ]);
    let html = write_scope(&rec, ITEM).expect("write");
    let started = std::time::Instant::now();
    let parsed =
        read_article_record(&html, Family::Fhr, &contract(), &Limits::default()).expect("read");
    let elapsed = started.elapsed();
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    let got = items
        .iter()
        .find(|(k, _)| k == "name")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert_eq!(got, Value::String(heavy));
    assert!(
        elapsed.as_millis() < 3000,
        "entity decode regressed to quadratic: {elapsed:?}"
    );
}

#[test]
fn many_distinct_properties_read_in_linear_time() {
    // Review P1/P2: read_scope's order bookkeeping was a linear scan per key.
    // Distinct *properties* (unknown keys fold into the record), exercising
    // read_scope end to end (round-2 review note: the parse-only version
    // never reached read_scope).
    let mut inner = String::new();
    for i in 0..4000 {
        inner.push_str(&format!(
            "<span itemprop=\"p{i}\" data-fhr-type=\"string\">t</span>"
        ));
    }
    let html = scalar_html(&inner);
    let started = std::time::Instant::now();
    let parsed = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect("read 4000 properties");
    let elapsed = started.elapsed();
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    assert_eq!(items.len(), 4001, "4000 properties plus schema");
    assert!(
        elapsed.as_millis() < 3000,
        "property scan regressed: {elapsed:?}"
    );
}

#[test]
fn huge_exponents_fail_closed_instead_of_overflowing() {
    let html = scalar_html(
        "<span itemprop=\"contigCount\" data-fhr-type=\"number\">10e9223372036854775807</span>",
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("bounded exponent required");
    assert_eq!(error.kind, ErrorKind::Invalid, "{error}");
    // The writer refuses the same class, keeping the round-trip symmetric.
    if let Ok(number) = Number::parse_json("1e99999999") {
        let rec = Value::Object(vec![
            ("schema".into(), Value::String(SCHEMA_URL.into())),
            ("contigCount".into(), Value::Number(number)),
        ]);
        let error = write_scope(&rec, ITEM).expect_err("writer bound");
        assert!(error.message.contains("is not JSON"), "{error}");
    }
}

#[test]
fn truncated_markup_fails_closed() {
    // Drop the final '>' of the OUTER close tag: the reference leaves the
    // scope open (Invalid), Rust must agree rather than read a record.
    let full = scalar_html("<span itemprop=\"name\">x</span>");
    let truncated = full.replacen("</span>", "</span", 2);
    let error = read_article_record(&truncated, Family::Fhr, &contract(), &Limits::default())
        .expect_err("truncated close tag");
    assert_eq!(error.kind, ErrorKind::Invalid, "{error}");
}

#[test]
fn script_raw_text_cannot_invent_attributes() {
    // Review P2: a string inside <script> must never surface as markup.
    let html = scalar_html(
        "<script>const s = '<span itemref=x>';</script><span itemprop=\"name\">ok</span>",
    );
    let parsed = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect("script body is inert raw text");
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    assert!(items.iter().any(|(k, _)| k == "name"), "name survives");
}

#[test]
fn rcdata_and_cdata_match_the_reference() {
    // textarea keeps markup as text; CDATA sections are consumed whole.
    let html = scalar_html("<textarea itemprop=\"name\">A<b>B</b></textarea>");
    assert_eq!(read_scalar(&html), Value::String("A<b>B</b>".into()));
    let html = scalar_html("<span itemprop=\"name\">A</span><![CDATA[ X > Y ]]>");
    assert_eq!(read_scalar(&html), Value::String("A".into()));
}

#[test]
fn p_closers_table_is_complete() {
    // <td> must close an open <p> (and li/dt/tr family alike).
    let html = scalar_html("<p itemprop=\"name\">A<td>B</td></p>");
    assert_eq!(read_scalar(&html), Value::String("A".into()));
}

#[test]
fn legacy_self_closing_leaves_append_without_implied_close() {
    let html = scalar_html("<p itemprop=\"name\">A<div />B</p>");
    assert_eq!(read_scalar(&html), Value::String("AB".into()));
}

#[test]
fn scope_depth_limit_matches_the_reference_measurement() {
    // The reference tests the OPEN stack: 128 nested elements under the
    // scope are accepted, the 129th is the first refusal.
    let inside = |levels: usize| -> String {
        format!(
            "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>{}{}</span>",
            "<i>".repeat(levels),
            "</i>".repeat(levels)
        )
    };
    parse(&inside(128), SelfClosing::Legacy, &Limits::default()).expect("128 accepted");
    let deep = inside(129);
    let error = match parse(&deep, SelfClosing::Legacy, &Limits::default()) {
        Ok(_) => panic!("129 levels must exceed the scope budget"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::Limit);
}

#[test]
fn typed_payloads_use_json_whitespace_only() {
    let error = read_article_record(
        &scalar_html("<span itemprop=\"contigCount\" data-fhr-type=\"integer\">\u{a0}17</span>"),
        Family::Fhr,
        &contract(),
        &Limits::default(),
    )
    .expect_err("NBSP must not be trimmed");
    assert_eq!(error.kind, ErrorKind::Invalid);
}

#[test]
fn untyped_conversion_preserves_unknown_schema_branches() {
    // anyOf:[integer, {}] has no single type: the value stays a string (M3).
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "schema": {"type": "string"},
            "name": {"anyOf": [{"type": "integer"}, {}]},
        },
    });
    let empty: std::collections::HashMap<&str, &serde_json::Value> =
        std::collections::HashMap::new();
    let contract = Contract {
        current: &schema,
        releases: empty,
    };
    let html = scalar_html("<span itemprop=\"name\">17</span>");
    let parsed =
        read_article_record(&html, Family::Fhr, &contract, &Limits::default()).expect("read");
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    let name = items
        .iter()
        .find(|(k, _)| k == "name")
        .map(|(_, v)| v.clone())
        .unwrap();
    assert_eq!(name, Value::String("17".into()));
}

#[test]
fn every_top_level_x_dash_key_is_refused_on_both_sides() {
    // M5 covers prefix-only/malformed keys: x-_a and x- are extension keys
    // for the reader; the writer must refuse to emit what the reader refuses.
    let html = scalar_html("<span itemprop=\"x-_a\" data-fhr-type=\"string\">v</span>");
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("M5 prefix rule");
    assert!(error.message.contains("extension fields"), "{error}");
    let rec = Value::Object(vec![
        ("schema".into(), Value::String(SCHEMA_URL.into())),
        ("x-".into(), Value::String("v".into())),
    ]);
    let error = write_scope(&rec, ITEM).expect_err("writer M5");
    assert!(error.message.contains("extension fields"), "{error}");
}

#[test]
fn writer_refuses_records_deeper_than_the_reader_accepts() {
    let mut deep = Value::String("leaf".into());
    for _ in 0..200 {
        deep = Value::Array(vec![deep]);
    }
    let rec = Value::Object(vec![
        ("schema".into(), Value::String(SCHEMA_URL.into())),
        ("tags".into(), deep),
    ]);
    let error = write_scope(&rec, ITEM).expect_err("depth cap");
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
}

#[test]
fn legacy_numeric_references_without_semicolon() {
    assert_eq!(
        read_scalar(&scalar_html("<span itemprop=\"name\">&#128;&#65</span>")),
        Value::String("\u{20ac}A".into())
    );
}

#[test]
fn fht_historical_alias_is_not_a_selector() {
    // selection.py excludes the FHR-Specification alias for shared FHT forms;
    // the readable shared-FHT path must reject it as a contract selection.
    let item = "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fht.json";
    let alias = "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fht.json";
    let html = format!(
        "<span itemscope itemtype=\"{item}\"><span itemprop=\"schema\">{alias}</span></span>"
    );
    let error = read_article_record(&html, Family::Fht, &contract(), &Limits::default())
        .expect_err("alias selection refused");
    assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
}

#[test]
fn apostrophe_escaping_is_byte_equal_to_the_reference() {
    assert_eq!(escape("O'Brien", true).unwrap(), "O&#x27;Brien");
}

// ------------------------------------- regression tests, review round 2
// ------------------------------------- (re-review 6134113795 at e0797f6)

#[test]
fn raised_limits_yield_limit_never_a_stack_abort() {
    // Re-review finding 1: caller-raised max_depth used to permit unbounded
    // native recursion (subprocess abort). The hard walk cap answers first.
    let lifted = Limits {
        max_html_chars: 64 * 1024 * 1024,
        max_depth: 1_000_000,
        max_document_depth: 1_000_000,
    };
    let deep = format!(
        "<span itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{SCHEMA_URL}</span>{}{}</span>",
        "<i>".repeat(50_000),
        "</i>".repeat(50_000)
    );
    let error = match read_article_record(&deep, Family::Fhr, &contract(), &lifted) {
        Ok(_) => panic!("50k nesting must not read"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::Limit, "{error}");
}

#[test]
fn long_acyclic_ref_chains_and_flat_siblings_are_accepted() {
    // Re-review finding 6: schema accounting charged the same $ref chain
    // twice and counted flat combinator siblings as depth.
    let mut defs = serde_json::Map::new();
    defs.insert("d0".into(), serde_json::json!({"type": "string"}));
    for i in 1..=66 {
        defs.insert(
            format!("d{i}"),
            serde_json::json!({"$ref": format!("#/definitions/d{}", i - 1)}),
        );
    }
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "schema": {"type": "string"},
            "name": {"$ref": "#/definitions/d66"},
            "wide": {"anyOf": [
                {"type": "string"}, {"type": "string"}, {"type": "string"}, {"type": "string"},
                {"type": "string"}, {"type": "string"}, {"type": "string"}, {"type": "string"}
            ]},
        },
        "$defs": defs,
        "definitions": defs,
    });
    let empty: std::collections::HashMap<&str, &serde_json::Value> =
        std::collections::HashMap::new();
    let contract = Contract {
        current: &schema,
        releases: empty,
    };
    let html = scalar_html("<span itemprop=\"name\">chained</span>");
    let parsed = read_article_record(&html, Family::Fhr, &contract, &Limits::default())
        .expect("66-link acyclic chain reads");
    let Value::Object(items) = &parsed.value else {
        panic!("object")
    };
    assert_eq!(
        items
            .iter()
            .find(|(k, _)| k == "name")
            .map(|(_, v)| v)
            .unwrap(),
        &Value::String("chained".into())
    );
}

#[test]
fn unsupported_named_references_are_diagnostics_not_quiet_divergence() {
    // Re-review finding 4: `&copy;` decoded differently from the reference.
    // The dialect now refuses explicit out-of-subset named references and
    // keeps overflowing numerics at HTML5's U+FFFD (reference parity).
    let error = read_article_record(
        &scalar_html("<span itemprop=\"name\">a&copy;b</span>"),
        Family::Fhr,
        &contract(),
        &Limits::default(),
    )
    .expect_err("&copy; is outside the dialect");
    assert_eq!(error.kind, ErrorKind::Invalid, "{error}");
    assert!(error.message.contains("character reference"), "{error}");
    assert_eq!(
        read_scalar(&scalar_html(
            "<span itemprop=\"name\">&#9999999999999;</span>"
        )),
        Value::String("\u{fffd}".into()),
        "overflow numeric follows the HTML5 replacement rule"
    );
}

#[test]
fn writer_refuses_foreign_itemtypes() {
    // Re-review finding 5: emitting scopes the reader would reject.
    let rec = Value::Object(vec![("schema".into(), Value::String(SCHEMA_URL.into()))]);
    let error =
        write_scope(&rec, "https://example.org/not-a-family.json").expect_err("foreign itemtype");
    assert_eq!(error.kind, ErrorKind::Unsupported, "{error}");
    assert!(
        error
            .message
            .contains("accepted FAIR-bioHeaders family itemtype"),
        "{error}"
    );
}

#[test]
fn repeated_schemaversion_properties_cannot_bind_one_contract() {
    // Re-review finding 3: two schemaVersion values must not silently take
    // the first.
    let html = scalar_html(
        "<span itemprop=\"schemaVersion\" data-fhr-type=\"integer\">1</span>\
         <span itemprop=\"schemaVersion\" data-fhr-type=\"integer\">2</span>",
    );
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("ambiguous version");
    assert_eq!(error.kind, ErrorKind::Invalid, "{error}");
    assert!(error.message.contains("repeated schemaVersion"), "{error}");
}

#[test]
fn absurd_precision_is_refused_not_scaled() {
    // Re-review finding 8: multi-kilobyte fraction zeros engaged the shared
    // normaliser's superlinear path; the dialect bounds digit counts.
    let zeros = "0".repeat(5000);
    let html = scalar_html(&format!(
        "<span itemprop=\"contigCount\" data-fhr-type=\"number\">1.{zeros}</span>"
    ));
    let error = read_article_record(&html, Family::Fhr, &contract(), &Limits::default())
        .expect_err("precision bound");
    assert_eq!(error.kind, ErrorKind::Invalid, "{error}");
}

#[test]
fn untyped_schemaversion_converts_exactly_like_extraction() {
    // Re-review finding 3: untyped `1` under the integer schemaVersion
    // property is an integer for the reference (extraction converts via the
    // schema type); the old code only looked at data-fhr-type and fell to
    // `main`.
    let current: serde_json::Value = serde_json::from_slice(
        fair_bioheaders_tools_bundles::schema("fhr-2.1.json").expect("current schema"),
    )
    .expect("current schema JSON");
    let legacy: serde_json::Value = serde_json::from_slice(
        fair_bioheaders_tools_bundles::schema("fhr-1.json").expect("legacy schema"),
    )
    .expect("legacy schema JSON");
    let contract = Contract {
        current: &current,
        releases: HashMap::from([("v0.3.1", &legacy)]),
    };
    let html = format!(
        "<span itemscope itemtype=\"{ITEM}\">\
         <span itemprop=\"schema\">{SCHEMA_URL}</span>\
         <span itemprop=\"schemaVersion\">1</span>\
         <span itemprop=\"genome\">Prosapia</span></span>"
    );
    let parsed =
        read_article_record(&html, Family::Fhr, &contract, &Limits::default()).expect("read");
    assert_eq!(
        parsed.contract, "v0.3.1",
        "untyped 1 must bind the release like typed 1"
    );
}
