// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P5 (T028, research R-03): every regular expression in the
//! contracts Specification v1.0.0 introduces is portable.
//!
//! The engine evaluates `pattern` with `regress` (ECMA-262, `u` flag). The
//! family's other hosts use Java's ECMA factory, ajv, or RE2-style engines,
//! so each pattern (and each `patternProperties` key) in the bundled FHR
//! 3.0, FHP 2.0 and FHGFF3 2.0 bytes must also compile in the Rust `regex`
//! crate after `\uXXXX` is rewritten as `\x{XXXX}`, with no lookaround, and
//! the two engines must agree on a set of probe strings. This is a test,
//! not a runtime path: the engine never uses `regex` for a contract.
//!
//! FHT 1.0, which v1.0.0 carries over unchanged from v0.7.0, is not in
//! scope: its released bytes keep `(?![\s\S])` lookaheads, which `regress`
//! accepts.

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

/// Every `pattern` value and `patternProperties` key in a schema, with its
/// JSON Pointer.
fn patterns(node: &Json, pointer: &str, out: &mut Vec<(String, String)>) {
    match node {
        Json::Object(map) => {
            for (key, value) in map {
                let child = format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1"));
                match (key.as_str(), value) {
                    ("pattern", Json::String(source)) => out.push((child.clone(), source.clone())),
                    ("patternProperties", Json::Object(keys)) => {
                        for source in keys.keys() {
                            out.push((format!("{child} (key)"), source.clone()));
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

/// `\uXXXX` → `\x{XXXX}`; every other escape is kept as written.
fn to_regex_syntax(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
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
        "10.1000/x",
        "10.1000/\u{3000}",
        "x-a",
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
        "https://w3id.org/fair-bioheaders/fhp/v1.0.0/",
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
fn v100_patterns_compile_in_regress_and_regex() {
    let files = v100_contracts();
    assert_eq!(
        files,
        ["fhgff3-2.0.json", "fhp-2.0.json", "fhr-3.0.json"],
        "the contracts v1.0.0 introduces"
    );
    let probes = probes();
    let mut wrong: Vec<String> = Vec::new();
    let mut compiled = 0;
    for file in &files {
        let bytes = fair_bioheaders_tools_bundles::schema(file).expect("bundled");
        let schema: Json = serde_json::from_slice(bytes).expect("schema JSON");
        let mut found = Vec::new();
        patterns(&schema, "", &mut found);
        assert!(!found.is_empty(), "{file}: no patterns");
        for (pointer, source) in found {
            let at = format!("{file}#{pointer} {source:?}");
            if has_lookaround(&source) {
                wrong.push(format!("{at}: lookaround"));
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
            for probe in &probes {
                let a = ecma.find(probe).is_some();
                let b = re.is_match(probe);
                if a != b {
                    wrong.push(format!("{at}: {probe:?} regress {a}, regex {b}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(compiled > 0);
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
    // FHT 1.0 is carried over with lookaheads; it is outside this check.
    let fht: Json =
        serde_json::from_slice(fair_bioheaders_tools_bundles::schema("fht-1.0.json").unwrap())
            .unwrap();
    let mut found = Vec::new();
    patterns(&fht, "", &mut found);
    assert!(found.iter().any(|(_, source)| has_lookaround(source)));
}
