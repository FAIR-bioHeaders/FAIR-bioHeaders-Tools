// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tools#307: reading, validating and writing a record with one very long
//! number takes time linear in its digits (it was quadratic: natively, in
//! a release build, about 3 s to validate and read 900,000 digits and 5 s
//! to combine them; 35 s to combine them in Wasm), and the results are
//! exact.

use fair_bioheaders_tools::{Container, Engine, Number, NumberKind, Operation, Value};
use std::time::{Duration, Instant};

const DIGITS: usize = 900_000;

/// A generous bound for each call below in a debug build on a loaded
/// machine (each takes well under a second in a release build); the
/// scaling test is the one that fails on quadratic code (in a debug build
/// the engine's own linear steps, unoptimized, take longer than the
/// quadratic conversions, which run in optimized `num-bigint`).
const BOUND: Duration = Duration::from_secs(60);

const YAML: &str = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\nschemaVersion: '2.1'\ngenome: Synthetic\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: 0.0.1\nmetadataAuthor:\n- name: A\n  uri: https://orcid.org/0000-0002-5719-4024\nassemblyAuthor:\n- name: D\n  uri: https://orcid.org/0000-0003-3192-6538\ndateCreated: '2022-03-21'\nmasking: soft-masked\n";

const JSON: &str = r#"{"schema":"https://w3id.org/fair-bioheaders/fhr/v0.6.0","schemaVersion":"2.1","genome":"Synthetic","taxon":{"name":"Homo sapiens","uri":"https://identifiers.org/taxonomy:9606"},"version":"0.0.1","metadataAuthor":[{"name":"A","uri":"https://orcid.org/0000-0002-5719-4024"}],"assemblyAuthor":[{"name":"D","uri":"https://orcid.org/0000-0003-3192-6538"}],"dateCreated":"2022-03-21","masking":"soft-masked""#;

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = f();
    let took = start.elapsed();
    assert!(took < BOUND, "{what} took {took:?} (bound {BOUND:?})");
    result
}

fn number(record: &Value) -> &Number {
    match record.get("x-n") {
        Some(Value::Number(n)) => n,
        other => panic!("x-n: {other:?}"),
    }
}

/// How long reading `lexeme` and writing its texts takes: the steps every
/// read, validation and combine of a number goes through (its value, its
/// canonical text, the JSON text the schema check parses, the JSON value).
fn cost(lexeme: &str) -> Duration {
    let start = Instant::now();
    let n = Number::parse_json(lexeme).unwrap();
    let canonical = n.canonical();
    let json = Value::Number(n).to_json();
    assert!(!canonical.is_empty() && json.is_number());
    start.elapsed()
}

/// The span the scaling test compares: 27 times the digits.
const SPAN: usize = 27;

/// 27 times the digits take about 27 times as long (linear); quadratic
/// code takes up to 729 times as long. Before Tools#307 the value was built
/// with `num-bigint`'s quadratic decimal parse, and a decimal's trailing
/// zeros were removed one division at a time: in this debug build (where
/// the unoptimized linear steps dilute the optimized quadratic parse) about
/// 160 times as long or more. The bound, 100, leaves almost 4 times the
/// linear ratio for noise on a loaded machine: each size's time is the
/// least of seven, the two sizes timed in turn so that a burst of load
/// slows both.
#[test]
fn numbers_are_read_and_written_in_linear_time() {
    const BOUND_RATIO: f64 = 100.0;
    const RUNS: usize = 7;
    type Shape = (&'static str, usize, fn(usize) -> String);
    let shapes: [Shape; 4] = [
        ("an integer", DIGITS, |n| format!("7{}", "3".repeat(n - 1))),
        ("a negative integer", DIGITS, |n| {
            format!("-7{}", "3".repeat(n - 1))
        }),
        ("a decimal", DIGITS, |n| format!("7{}.5", "3".repeat(n - 2))),
        // Fewer digits: the quadratic removal of trailing zeros took about
        // 4 s for 270,000.
        ("a decimal with trailing zeros", 270_000, |n| {
            format!("7{}.0", "0".repeat(n - 2))
        }),
    ];
    for (what, digits, lexeme) in shapes {
        let (small_text, large_text) = (lexeme(digits / SPAN), lexeme(digits));
        let (mut small, mut large) = (Duration::MAX, Duration::MAX);
        for _ in 0..RUNS {
            small = small.min(cost(&small_text));
            large = large.min(cost(&large_text));
        }
        let ratio = large.as_secs_f64() / small.as_secs_f64().max(1e-6);
        eprintln!(
            "{what}: {} digits {small:?}, {digits} digits {large:?}: {ratio:.1} times",
            digits / SPAN
        );
        assert!(
            ratio < BOUND_RATIO,
            "{what}: {digits} digits took {large:?}, {} digits {small:?}: {ratio:.1} times",
            digits / SPAN
        );
    }
}

#[test]
fn a_long_integer_reads_validates_and_combines_exactly() {
    let engine = Engine::new().unwrap();
    let digits = format!("7{}1", "0".repeat(DIGITS - 2));
    let mut outputs = Vec::new();
    for (sign, container, metadata) in [
        (
            "",
            Container::MetadataYaml,
            format!("{YAML}x-n: {digits}\n"),
        ),
        (
            "-",
            Container::MetadataYaml,
            format!("{YAML}x-n: -{digits}\n"),
        ),
        (
            "",
            Container::MetadataJson,
            format!("{JSON},\"x-n\":{digits}}}"),
        ),
    ] {
        let report = timed("verify_bytes", || {
            engine
                .verify_bytes(Operation::Validate, container, metadata.as_bytes())
                .unwrap()
        });
        // What the same record with a short integer gives.
        let short = metadata.replace(digits.as_str(), "7");
        let expected = engine
            .verify_bytes(Operation::Validate, container, short.as_bytes())
            .unwrap();
        assert_eq!(
            format!("{:?}", report.diagnostics),
            format!("{:?}", expected.diagnostics)
        );
        let record = timed("read_metadata", || {
            engine
                .read_metadata(container, metadata.as_bytes())
                .unwrap()
        });
        let n = number(&record);
        assert_eq!(n.kind(), NumberKind::Int);
        assert_eq!(n.lexeme(), format!("{sign}{digits}"));
        // An integer's canonical and JSON texts are its digits at any
        // length (Tools#335: past 1,000 digits they were `<digits>e0`).
        assert_eq!(n.canonical(), format!("{sign}{digits}"));
        assert_eq!(n.json_text(), format!("{sign}{digits}"));
        assert_eq!(n.as_i64(), None);
        assert!(n.differs_in_python());
        let combined = timed("combine_bytes", || {
            engine
                .combine_bytes(
                    metadata.as_bytes(),
                    container,
                    b">s\nACGT\n",
                    Container::Fasta,
                )
                .unwrap()
        });
        let text = String::from_utf8(combined.output).unwrap();
        assert!(
            text.contains(&format!("\n;~x-n: {sign}{digits}\n")),
            "the header writes the integer exactly"
        );
        outputs.push(text);
    }
    // YAML and JSON metadata give the same file.
    assert_eq!(outputs[0], outputs[2]);
}

#[test]
fn a_long_decimal_reads_validates_and_combines_exactly() {
    let engine = Engine::new().unwrap();
    // Digits on both sides of the point: 1.000...0001. 500,000 digits here;
    // from 655,360 on, Rust's `f64` parsing of the exact text
    // `1000...0001e-N` gave infinity (it stops reading an exponent at
    // 65,536), so R13 refused the record until Tools#333 (engine `value`
    // tests `long_fractions_*` cover that boundary).
    const DECIMAL_DIGITS: usize = 500_000;
    let fraction = format!("{}1", "0".repeat(DECIMAL_DIGITS - 2));
    for (container, metadata) in [
        (
            Container::MetadataYaml,
            format!("{YAML}x-n: 1.{fraction}\n"),
        ),
        (
            Container::MetadataJson,
            format!("{JSON},\"x-n\":1.{fraction}}}"),
        ),
    ] {
        timed("verify_bytes", || {
            engine
                .verify_bytes(Operation::Validate, container, metadata.as_bytes())
                .unwrap()
        });
        let record = timed("read_metadata", || {
            engine
                .read_metadata(container, metadata.as_bytes())
                .unwrap()
        });
        let n = number(&record);
        assert_eq!(n.kind(), NumberKind::Decimal);
        assert_eq!(
            n.canonical(),
            format!("1{fraction}e-{}", DECIMAL_DIGITS - 1)
        );
        assert_eq!(n.to_f64(), 1.0);
        assert!(!n.is_integral());
        let combined = timed("combine_bytes", || {
            engine
                .combine_bytes(
                    metadata.as_bytes(),
                    container,
                    b">s\nACGT\n",
                    Container::Fasta,
                )
                .unwrap()
        });
        // Written as Python's float, as before.
        let text = String::from_utf8(combined.output).unwrap();
        assert!(text.contains("\n;~x-n: 1.0\n"), "{text}");
    }
}
