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
//! What it does NOT cover: hosts whose `$` (without a multi-line flag) also
//! matches before a final line feed, as Python `re`, PCRE and Java
//! `java.util.regex` do. ECMA-262 and `regex` agree that `$` is the end of
//! the text; those hosts do not. Under them most `$`-anchored v1.0.0
//! patterns accept a value with one trailing `\n`: a `taxon.uri`, an ORCID
//! or ROR `uri`, a link, `schema`, an identifier, `scholarlyArticle`,
//! `masking`, and so on. Only fields with a second guard are protected:
//! `checksum` and `seqcol_id` by `maxLength`, `schemaVersion` by its `enum`,
//! the R15 keys by `propertyNames`; on the link, taxon and author fields
//! `format: uri` catches it where a host asserts formats.
//! `trailing_line_feed_gap_under_python_style_dollar` pins that list, so a
//! Specification fix shows up as a change to this test. The engine itself
//! is unaffected.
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

/// The known gap (specs/020 P5 review M1): the `$`-anchored v1.0.0
/// patterns under which a host whose `$` also matches before a final line
/// feed (Python `re`, PCRE, Java) accepts a value with a trailing `\n`.
/// Simulated: a probe the pattern matches (in `regress`), plus `\n`, which
/// no `maxLength`, `enum`, `const` or `propertyNames` guard beside it
/// rejects. ` [format: uri]` marks a field where a host that asserts
/// `format: uri` still rejects it (the ORCID/ROR `then` patterns sit under
/// an author `uri` that has `format: uri` too). When the Specification adds
/// a guard, its entry leaves this list.
#[test]
fn trailing_line_feed_gap_under_python_style_dollar() {
    let expected: &[(&str, &[&str])] = &[
        (
            "fhgff3-2.0.json",
            &[
                "/$defs/Completeness/properties/lineageDataset/pattern",
                "/$defs/FHGFF3/properties/annotationProtocol/pattern [format: uri]",
                "/$defs/FHGFF3/properties/identifier/items/pattern",
                "/$defs/FHGFF3/properties/relatedLink/items/pattern [format: uri]",
                "/$defs/FHGFF3/properties/schema/pattern",
                "/$defs/FHGFF3/properties/scholarlyArticle/pattern",
                "/$defs/FeatureCount/properties/featureType/pattern",
                "/$defs/GenomeReference/properties/accession/pattern",
                "/$defs/IdentifiedTaxon/properties/uri/pattern [format: uri]",
                "/$defs/LinkedAccessionID/properties/url/pattern [format: uri]",
                "/$defs/NamedAuthor/properties/uri/pattern [format: uri]",
                "/$defs/NamedAuthor/allOf/0/then/properties/uri/pattern",
                "/$defs/NamedAuthor/allOf/1/then/properties/uri/pattern",
                "/$defs/NamedSoftware/properties/uri/pattern [format: uri]",
                "/$defs/NamedSource/properties/url/pattern [format: uri]",
                "/properties/annotationProtocol/pattern [format: uri]",
                "/properties/identifier/items/pattern",
                "/properties/relatedLink/items/pattern [format: uri]",
                "/properties/schema/pattern",
                "/properties/scholarlyArticle/pattern",
            ],
        ),
        (
            "fhp-2.0.json",
            &[
                "/$defs/Completeness/properties/lineageDataset/pattern",
                "/$defs/FHP/properties/identifier/items/pattern",
                "/$defs/FHP/properties/predictionProtocol/pattern [format: uri]",
                "/$defs/FHP/properties/relatedLink/items/pattern [format: uri]",
                "/$defs/FHP/properties/schema/pattern",
                "/$defs/FHP/properties/scholarlyArticle/pattern",
                "/$defs/IdentifiedTaxon/properties/uri/pattern [format: uri]",
                "/$defs/LinkedAccessionID/properties/url/pattern [format: uri]",
                "/$defs/NamedAuthor/properties/uri/pattern [format: uri]",
                "/$defs/NamedAuthor/allOf/0/then/properties/uri/pattern",
                "/$defs/NamedAuthor/allOf/1/then/properties/uri/pattern",
                "/$defs/NamedSoftware/properties/uri/pattern [format: uri]",
                "/$defs/NamedSource/properties/url/pattern [format: uri]",
                "/properties/identifier/items/pattern",
                "/properties/predictionProtocol/pattern [format: uri]",
                "/properties/relatedLink/items/pattern [format: uri]",
                "/properties/schema/pattern",
                "/properties/scholarlyArticle/pattern",
            ],
        ),
        (
            "fhr-3.0.json",
            &[
                "/properties/schema/pattern",
                "/properties/taxon/properties/uri/pattern [format: uri]",
                "/properties/accessionID/properties/url/pattern [format: uri]",
                "/properties/scholarlyArticle/pattern",
                "/properties/identifier/items/pattern",
                "/properties/relatedLink/items/pattern [format: uri]",
                "/properties/masking/pattern",
                "/properties/assemblySoftware/anyOf/1/items/properties/uri/pattern [format: uri]",
                "/properties/assemblyProtocol/pattern [format: uri]",
                "/definitions/author/allOf/0/then/properties/uri/pattern",
                "/definitions/author/allOf/1/then/properties/uri/pattern",
                "/definitions/agentUri/pattern [format: uri]",
            ],
        ),
    ];
    let probes = probes();
    let mut got: Vec<(String, Vec<String>)> = Vec::new();
    let mut guarded = 0;
    for (file, found) in v100_patterns() {
        let mut gaps = Vec::new();
        for Found {
            pointer,
            source,
            holder,
        } in found
        {
            if !ends_in_dollar(&source) {
                continue;
            }
            let ecma = regress::Regex::with_flags(&source, "u").unwrap();
            let key = pointer.ends_with(" (key)");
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
                !(too_long || not_listed || key_guard)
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
        got.push((file, gaps));
    }
    let expected: Vec<(String, Vec<String>)> = expected
        .iter()
        .map(|(file, gaps)| {
            (
                (*file).to_owned(),
                gaps.iter().map(|g| (*g).to_owned()).collect(),
            )
        })
        .collect();
    assert_eq!(got, expected);
    // `checksum`, `seqcol_id`, `schemaVersion` and the R15 keys.
    assert!(guarded > 0);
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
