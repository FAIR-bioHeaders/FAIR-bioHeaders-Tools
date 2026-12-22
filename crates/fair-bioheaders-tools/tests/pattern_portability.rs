// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P5 (T028, research R-03): the regular expressions of the
//! contracts Specification v1.0.0 introduces (FHR 3.0, FHP 2.0, FHGFF3 2.0)
//! compile in both `regress` and `regex`, and the two agree.
//!
//! The engine evaluates `pattern` with `regress` (ECMA-262, `u` flag). Each
//! pattern (and each `patternProperties` key) in those bundled bytes must
//! also compile in the Rust `regex` crate (RE2 syntax) after `\uXXXX` is
//! rewritten as `\x{XXXX}`, use no lookaround and no `\d`, `\w`, `\b` (or
//! `\s`) shorthand, and give the same answer as `regress` on every probe
//! string; every pattern has a matching and a non-matching probe. This is
//! a test, not a runtime path: the engine never uses `regex` for a
//! contract.
//!
//! Hosts whose `$` (without a multi-line flag) also matches before a final
//! line feed, as Python `re`, PCRE and Java `java.util.regex` do, are
//! covered by the Specification, not by `regex`: ECMA-262 and `regex` agree
//! that `$` is the end of the text; those hosts do not. Since Specification
//! 896341a (FAIR-bioHeaders/FAIR-bioHeaders-Specification#331) every
//! `$`-anchored v1.0.0 pattern has a second guard that rejects a value with
//! one trailing `\n`: `"not": {"pattern": "\n"}` beside it, or `maxLength`
//! (`checksum`, `seqcol_id`), an `enum` (`schemaVersion`) or
//! `propertyNames` (the R15 keys).
//! `trailing_line_feed_gap_under_python_style_dollar` pins that no field is
//! left open, so a Specification change that drops a guard shows up as a
//! change to this test. The engine itself is unaffected.
//!
//! FHT 1.0, which v1.0.0 carries over unchanged from v0.7.0, is not in
//! scope: its released bytes keep four `(?![\s\S])` lookahead patterns,
//! which `regress` accepts but RE2-style engines do not.

use serde_json::Value as Json;
use std::collections::BTreeSet;

/// The contract files first bundled by the v1.0.0 release row: in
/// `releases.v1.0.0` and in no earlier release.
fn v100_contracts() -> Vec<String> {
    let bundle: Json =
        serde_json::from_str(fair_bioheaders_tools_bundles::BUNDLE_JSON).expect("bundle.json");
    let releases = bundle["releases"].as_object().expect("releases");
    let earlier: BTreeSet<&str> = releases
        .iter()
        .filter(|(release, _)| release.as_str() != "v1.0.0")
        .flat_map(|(_, row)| row.as_object().unwrap().values())
        .map(|file| file.as_str().unwrap())
        .collect();
    let mut files: Vec<String> = releases["v1.0.0"]
        .as_object()
        .expect("v1.0.0 row")
        .values()
        .map(|file| file.as_str().unwrap())
        .filter(|file| !earlier.contains(file))
        .map(str::to_owned)
        .collect();
    files.sort();
    files
}

/// A pattern found in a schema.
struct Found {
    /// JSON Pointer to the `pattern` keyword, or to `patternProperties`
    /// followed by ` (key)`.
    pointer: String,
    source: String,
    /// The schema object holding it.
    holder: Json,
}

/// Every `pattern` value and `patternProperties` key in a schema.
fn patterns(node: &Json, pointer: &str, out: &mut Vec<Found>) {
    match node {
        Json::Object(map) => {
            for (key, value) in map {
                let child = format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1"));
                match (key.as_str(), value) {
                    ("pattern", Json::String(source)) => out.push(Found {
                        pointer: child.clone(),
                        source: source.clone(),
                        holder: node.clone(),
                    }),
                    ("patternProperties", Json::Object(keys)) => {
                        for source in keys.keys() {
                            out.push(Found {
                                pointer: format!("{child} (key)"),
                                source: source.clone(),
                                holder: node.clone(),
                            });
                        }
                    }
                    _ => {}
                }
                patterns(value, &child, out);
            }
        }
        Json::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                patterns(item, &format!("{pointer}/{index}"), out);
            }
        }
        _ => {}
    }
}

fn v100_patterns() -> Vec<(String, Vec<Found>)> {
    let files = v100_contracts();
    assert_eq!(
        files,
        ["fhgff3-2.0.json", "fhp-2.0.json", "fhr-3.0.json"],
        "the contracts v1.0.0 introduces"
    );
    files
        .into_iter()
        .map(|file| {
            let bytes = fair_bioheaders_tools_bundles::schema(&file).expect("bundled");
            let schema: Json = serde_json::from_slice(bytes).expect("schema JSON");
            let mut found = Vec::new();
            patterns(&schema, "", &mut found);
            assert!(!found.is_empty(), "{file}: no patterns");
            (file, found)
        })
        .collect()
}

/// `\uXXXX` → `\x{XXXX}`; every other escape is kept as written.
fn to_regex_syntax(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                assert!(
                    hex.len() == 4 && hex.chars().all(|h| h.is_ascii_hexdigit()),
                    "\\u without four hex digits in {source:?}"
                );
                out.push_str(&format!("\\x{{{hex}}}"));
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Lookaround of any kind (ECMA-262 and the forms other engines spell).
fn has_lookaround(source: &str) -> bool {
    ["(?=", "(?!", "(?<=", "(?<!"]
        .iter()
        .any(|form| source.contains(form))
}

/// The class shorthands whose meaning differs between engines (ASCII or
/// Unicode digits, word characters and boundaries, white space).
fn shorthands(source: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(e @ ('d' | 'D' | 'w' | 'W' | 'b' | 'B' | 's' | 'S')) = chars.next() {
                out.push(e);
            }
        }
    }
    out
}

/// Whether the pattern ends in an unescaped `$`.
fn ends_in_dollar(source: &str) -> bool {
    let Some(head) = source.strip_suffix('$') else {
        return false;
    };
    head.chars().rev().take_while(|c| *c == '\\').count() % 2 == 0
}

/// Strings both engines must judge alike for every pattern: blank and
/// non-blank text, every character the schema's space class lists, line
/// ends, non-ASCII and the link, taxon, identifier and checksum forms.
fn probes() -> Vec<String> {
    let mut out: Vec<String> = [
        "",
        "a",
        "x",
        "-",
        "3.0",
        "03.0",
        "3.0\n",
        "\u{663}.\u{660}",
        "10.1000/x",
        "10.1000/\u{3000}",
        "x-a",
        "x-é",
        "x-",
        "x-a\n",
        "test:1",
        "test:\u{2028}",
        "test: x ",
        "repeat-masked",
        "hard-masked\n",
        "https://example.org/x",
        "HTTP://example.org/",
        "ftp://ftp.example.org/",
        "doi:10.0000/x",
        "urn:x:y",
        "info:x",
        "javascript:void(0)",
        "https:///x",
        "http://?q",
        "http://#f",
        "http://:80/",
        "http://@h/",
        "http://.h/",
        "http://[2001:db8::1]:8080/",
        "https://éx.example/",
        "https://example.org/a b",
        "https://example.org/\n",
        "https://identifiers.org/taxonomy:9606",
        "https://identifiers.org/taxonomy:09606",
        "https://identifiers.org/taxonomy:9606\n",
        "https://purl.obolibrary.org/obo/NCBITaxon_9606",
        "https://www.ncbi.nlm.nih.gov/datasets/taxonomy/9606/",
        "https://orcid.org/0000-0002-1825-0097",
        "https://orcid.org/0000-0002-1825-009X\n",
        "https://ror.org/05dxps055",
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/v1.0.0/fhr.json",
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhgff3.json",
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/v1.0.0/fhp.json",
        "https://w3id.org/fair-bioheaders/fhp/v1.0.0/",
        "https://w3id.org/fair-bioheaders/fhgff3/v1.0.0",
        "eukaryota_odb10",
        "eukaryota_odb10.2",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB=",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n",
        "abcdefghijklmnopqrstuvwxyz012345",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    for c in (0u32..=0x20)
        .chain([0x7f, 0x85, 0xa0, 0x1680, 0x180e, 0x200b])
        .chain(0x2000..=0x200a)
        .chain([0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff, 0x10000])
    {
        let c = char::from_u32(c).unwrap();
        out.push(c.to_string());
        out.push(format!("a{c}"));
        out.push(format!("{c}{c}"));
    }
    out
}

#[test]
fn v100_patterns_compile_in_regress_and_regex_and_agree() {
    let probes = probes();
    let mut wrong: Vec<String> = Vec::new();
    let mut compiled = 0;
    for (file, found) in v100_patterns() {
        for Found {
            pointer, source, ..
        } in found
        {
            let at = format!("{file}#{pointer} {source:?}");
            if has_lookaround(&source) {
                wrong.push(format!("{at}: lookaround"));
            }
            let short = shorthands(&source);
            if !short.is_empty() {
                wrong.push(format!("{at}: class shorthand {short:?}"));
            }
            let ecma = match regress::Regex::with_flags(&source, "u") {
                Ok(ecma) => ecma,
                Err(e) => {
                    wrong.push(format!("{at}: regress (u): {e}"));
                    continue;
                }
            };
            let rewritten = to_regex_syntax(&source);
            let re = match regex::Regex::new(&rewritten) {
                Ok(re) => re,
                Err(e) => {
                    wrong.push(format!("{at}: regex {rewritten:?}: {e}"));
                    continue;
                }
            };
            compiled += 1;
            let (mut matched, mut missed) = (0, 0);
            for probe in &probes {
                let a = ecma.find(probe).is_some();
                let b = re.is_match(probe);
                if a != b {
                    wrong.push(format!("{at}: {probe:?} regress {a}, regex {b}"));
                }
                if a {
                    matched += 1;
                } else {
                    missed += 1;
                }
            }
            if matched == 0 || missed == 0 {
                wrong.push(format!(
                    "{at}: probes {matched} matching, {missed} not; add probes for both"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(compiled > 0);
}

/// specs/020 P5 review M1, closed by the Specification: no `$`-anchored
/// v1.0.0 pattern lets a host whose `$` also matches before a final line
/// feed (Python `re`, PCRE, Java) accept a value with a trailing `\n`.
/// Simulated: a probe the pattern matches (in `regress`), plus `\n`, which
/// some guard beside the pattern must reject: `not: {pattern: "\n"}`
/// (FAIR-bioHeaders/FAIR-bioHeaders-Specification#331 at 896341a),
/// `maxLength`, `enum`, `const`, or `propertyNames` for a key. A field
/// with none is listed, marked ` [format: uri]` where a host that asserts
/// `format: uri` would still reject it; the list is empty for every file.
/// The per-file counts pin how many patterns are `$`-anchored and how many
/// of those carry the line-feed guard, so a Specification change that adds
/// a pattern or drops a guard shows up here.
#[test]
fn trailing_line_feed_gap_under_python_style_dollar() {
    // (file, `$`-anchored patterns and `patternProperties` keys, of them
    // with the line-feed guard, fields left open).
    let expected: &[(&str, usize, usize, &[&str])] = &[
        ("fhgff3-2.0.json", 29, 20, &[]),
        ("fhp-2.0.json", 26, 18, &[]),
        ("fhr-3.0.json", 16, 12, &[]),
    ];
    let probes = probes();
    let mut got: Vec<(String, usize, usize, Vec<String>)> = Vec::new();
    let mut guarded = 0;
    for (file, found) in v100_patterns() {
        let mut gaps = Vec::new();
        let mut anchored = 0;
        let mut line_feed_guarded = 0;
        for Found {
            pointer,
            source,
            holder,
        } in found
        {
            if !ends_in_dollar(&source) {
                continue;
            }
            anchored += 1;
            let key = pointer.ends_with(" (key)");
            // The Specification's trailing-line-feed guard beside the
            // pattern.
            let line_feed_guard = !key && holder["not"]["pattern"].as_str() == Some("\n");
            if line_feed_guard {
                line_feed_guarded += 1;
            }
            let ecma = regress::Regex::with_flags(&source, "u").unwrap();
            // A value the host would accept: the pattern matches `probe`,
            // so a Python-style `$` also matches before the added `\n`,
            // which ECMA-262 rejects.
            let accepted = probes.iter().any(|probe| {
                if probe.ends_with('\n') || ecma.find(probe).is_none() {
                    return false;
                }
                let value = format!("{probe}\n");
                assert!(ecma.find(&value).is_none(), "{file}#{pointer}: {value:?}");
                let too_long = holder
                    .get("maxLength")
                    .and_then(Json::as_u64)
                    .is_some_and(|max| value.chars().count() as u64 > max);
                let not_listed = holder
                    .get("enum")
                    .and_then(Json::as_array)
                    .is_some_and(|values| !values.iter().any(|v| v == value.as_str()))
                    || holder.get("const").is_some_and(|v| v != value.as_str());
                let key_guard =
                    key && holder["propertyNames"]["not"]["pattern"].as_str() == Some("\n");
                !(too_long || not_listed || key_guard || line_feed_guard)
            });
            if accepted {
                let uri = holder.get("format").and_then(Json::as_str) == Some("uri");
                gaps.push(if uri {
                    format!("{pointer} [format: uri]")
                } else {
                    pointer
                });
            } else {
                guarded += 1;
            }
        }
        got.push((file, anchored, line_feed_guarded, gaps));
    }
    let expected: Vec<(String, usize, usize, Vec<String>)> = expected
        .iter()
        .map(|(file, anchored, line_feed, gaps)| {
            (
                (*file).to_owned(),
                *anchored,
                *line_feed,
                gaps.iter().map(|g| (*g).to_owned()).collect(),
            )
        })
        .collect();
    assert_eq!(got, expected);
    // Every `$`-anchored pattern: the line-feed guard, or `maxLength`
    // (`checksum`, `seqcol_id`), `enum` (`schemaVersion`) or
    // `propertyNames` (the R15 keys).
    assert_eq!(guarded, 16 + 26 + 29);
}

#[test]
fn rewrite_and_lookaround_detection() {
    assert_eq!(
        to_regex_syntax(r"[^\t\u2028\ufeff]"),
        r"[^\t\x{2028}\x{feff}]"
    );
    assert_eq!(to_regex_syntax(r"\\u0041"), r"\\u0041");
    assert_eq!(to_regex_syntax(r"\x1c\-"), r"\x1c\-");
    for lookaround in [r"a(?![\s\S])", "(?=a)", "(?<=a)b", "(?<!a)b"] {
        assert!(has_lookaround(lookaround), "{lookaround}");
    }
    assert!(!has_lookaround("(?:a)|[?!]"));
    assert_eq!(shorthands(r"^\d\w\b[\s]\S$"), ['d', 'w', 'b', 's', 'S']);
    assert!(shorthands(r"\\d[0-9]\x1c").is_empty());
    assert!(ends_in_dollar("^a$"));
    assert!(!ends_in_dollar(r"^a\$"));
    assert!(ends_in_dollar(r"^a\\$"));
    // FHT 1.0 is carried over with four lookahead patterns (counted per
    // distinct source); it is outside this check.
    let fht: Json =
        serde_json::from_slice(fair_bioheaders_tools_bundles::schema("fht-1.0.json").unwrap())
            .unwrap();
    let mut found = Vec::new();
    patterns(&fht, "", &mut found);
    let lookahead: BTreeSet<&str> = found
        .iter()
        .map(|f| f.source.as_str())
        .filter(|source| has_lookaround(source))
        .collect();
    assert_eq!(lookahead.len(), 4, "{lookahead:?}");
}
