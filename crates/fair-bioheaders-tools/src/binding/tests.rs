// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::document::{KeyStyle, Sink, Walk, count, write};
use super::failure::{Failure, code, cut_text};
use super::options;
use super::room::{Basis, RoomPlan, no_reserve};
use crate::engine::{Container, Engine, EngineError, LimitKind, Operation};
use crate::migrate::{Ledger, LedgerEntry, MigrateError, MigrateOptions};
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
        assert_eq!(
            text(&Keys(&doc), KeyStyle::Snake),
            doc.to_string(),
            "{what}"
        );
        // Camel changes keys only: the values, in order, are the same.
        let camel = parse(text(&Keys(&doc), KeyStyle::Camel));
        assert_eq!(camel, recased(&doc), "{what}");
    }
}

/// `value` with every key in `camelCase`, by the C ABI's rule.
fn recased(value: &Json) -> Json {
    match value {
        Json::Array(items) => items.iter().map(recased).collect(),
        Json::Object(items) => items
            .iter()
            .map(|(k, v)| {
                let mut parts = k.split('_');
                let mut key = parts.next().unwrap().to_owned();
                for part in parts {
                    let mut chars = part.chars();
                    key.extend(chars.next().map(|c| c.to_ascii_uppercase()));
                    key.push_str(chars.as_str());
                }
                (key, recased(v))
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
    struct Grows(std::cell::Cell<u32>);
    impl Walk for Grows {
        fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
            self.0.set(self.0.get() * 10);
            sink.number_text(&self.0.get().to_string())
        }
    }
    let result = std::panic::catch_unwind(|| write(&Grows(1.into()), KeyStyle::Snake));
    // A debug build asserts; a release build returns the failure.
    assert_eq!(result.is_err(), cfg!(debug_assertions));
    if let Ok(written) = result {
        assert_eq!(written.unwrap_err().code, code::INTERNAL);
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
    let parts = format_args!("{}{}{}", "x".repeat(1023), "é", "y").to_string();
    assert_eq!(cut(parts), format!("{}{note}", "x".repeat(1023)));
}

/// T021: the text's length bounds the nodes, up to the reader's limit.
#[test]
fn a_read_plan_covers_a_node_a_byte_up_to_the_limit() {
    let bytes = |len, limit| RoomPlan::read_json("x", len, limit).bytes;
    let node = bytes(0, 9) - bytes(0, 0).min(bytes(0, 9));
    assert_eq!(node, 0, "an empty text plans one node whatever the limit");
    let per_node = bytes(10, 5) - bytes(10, 4);
    assert!(per_node >= 4 * std::mem::size_of::<(String, Value)>());
    let base = bytes(10, 0) - per_node;
    for len in [10usize] {
        for limit in 0..len as u64 + 5 {
            let nodes = (len + 1).min(limit as usize + 1);
            assert_eq!(bytes(len, limit), base + nodes * per_node, "{len} {limit}");
        }
    }
    assert_eq!(bytes(usize::MAX, u64::MAX), usize::MAX, "saturates");
    let plan = RoomPlan::read_json("x", 7, 3);
    assert_eq!(
        plan.basis,
        Basis::PerByte {
            len: 7,
            node_limit: 3
        }
    );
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
                assert_eq!(a.document(&engine), Some(b.to_json_value(&engine)));
            }
            (a, b) => panic!("{json}: {a:?} and {b:?}"),
        }
        assert_eq!(plans.is_empty(), json.len() > 400, "{json}");
    }
    let empty = options::migrate(&engine, b"", &mut |_| panic!("no room")).unwrap();
    assert_eq!(empty.later.bytes, 0);
    let part = options::migrate_part(&engine, "label", b"1", &mut no_reserve).unwrap_err();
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
    for none in ["", " \n", "null", " null "] {
        assert!(read(none).unwrap().is_none(), "{none:?}");
    }
    let entry = read(r#"{"file":null,"header_type":"FHR","old":"a","new":"b"}"#);
    assert_eq!(
        entry.unwrap(),
        Some(LedgerEntry::new(None, "FHR", "a", "b"))
    );
    for (json, message) in [
        ("[0,0]", "must be a ledger_entry object or null"),
        ("{", "not a ledger_entry: "),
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
    for (json, message) in [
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
