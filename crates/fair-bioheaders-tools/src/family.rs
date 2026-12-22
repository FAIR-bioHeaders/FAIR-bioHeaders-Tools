// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Family predicates outside JSON Schema: container pairing (R17), link
//! schemes (R14 warnings), FASTA record markers (R11 warnings) and FHGFF3
//! native-directive cross-checks (warnings). Ports of
//! `validate_header_family`, `link_scheme_warnings`, `record_marker_warnings`
//! and `cross_check` in the Python reference.

use crate::diagnostics::Code;
use crate::framing::Kind;
use crate::report::Diagnostic;
use crate::value::Value;
use serde_json::Value as Json;

/// R17: whether the header type may ride in this container.
pub fn check_container(kind: Kind, header_type: &str, fht_available: bool) -> Option<Diagnostic> {
    let (name, allowed): (&str, Vec<&str>) = match kind {
        Kind::Fasta if fht_available => ("FASTA", vec!["FHR", "FHP", "FHT"]),
        Kind::Fasta => ("FASTA", vec!["FHR", "FHP"]),
        Kind::Gfa => ("GFA", vec!["FHR"]),
        Kind::Gff3 => ("GFF3", vec!["FHGFF3"]),
    };
    if allowed.contains(&header_type) {
        return None;
    }
    Some(Diagnostic::new(
        Code::R17ContainerMismatch,
        format!(
            "{header_type} metadata is incompatible with {name}; expected {} metadata",
            allowed.join(" or ")
        ),
    ))
}

const LINK_SCHEMES: [&str; 6] = ["http", "https", "ftp", "urn", "doi", "info"];
const URL_SCHEMES: [&str; 3] = ["http", "https", "ftp"];

/// Python `URI_FORM`: a scheme, a colon, then one or more characters that are not whitespace, C0/C1 controls or bidirectional marks and overrides (U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069); full match.
fn uri_scheme(value: &str) -> Option<String> {
    let colon = value.find(':')?;
    let scheme = &value[..colon];
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')) {
        return None;
    }
    let rest = &value[colon + 1..];
    if rest.is_empty() {
        return None;
    }
    let bad = |c: char| {
        c.is_whitespace()
            || (c as u32) <= 0x1f
            || (0x7f..=0x9f).contains(&(c as u32))
            || matches!(c as u32, 0x200e | 0x200f | 0x202a..=0x202e | 0x2066..=0x2069)
            || is_py_whitespace(c)
    };
    if rest.chars().any(bad) {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

/// Python `\s` for `str` patterns: Unicode whitespace plus \x1c-\x1f.
fn is_py_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c as u32, 0x1c..=0x1f | 0x85)
}

fn link_problem(value: &str) -> Option<String> {
    let scheme = uri_scheme(value);
    if let Some(s) = &scheme {
        if LINK_SCHEMES.contains(&s.as_str()) {
            let rest = &value[s.len() + 1..];
            if !URL_SCHEMES.contains(&s.as_str()) {
                return None;
            }
            if rest.starts_with("//") && rest.len() > 2 && rest.as_bytes()[2] != b'/' {
                return None;
            }
        }
    }
    Some(match scheme {
        None => "is not an absolute URI".to_owned(),
        Some(s) if URL_SCHEMES.contains(&s.as_str()) => format!("is not an absolute {s} URL"),
        Some(s) => format!("uses the URI scheme {}", crate::yaml::py_repr(&s)),
    })
}

fn resolve<'a>(mut schema: &'a Json, root: &'a Json) -> &'a Json {
    let mut seen: Vec<String> = Vec::new();
    while let Some(Json::String(reference)) = schema.get("$ref") {
        if !reference.starts_with("#/") || seen.contains(reference) {
            break;
        }
        seen.push(reference.clone());
        match root.pointer(&reference[1..]) {
            Some(target) => schema = target,
            None => break,
        }
    }
    schema
}

/// A `format: uri` value: its path, the value, and whether the schema that
/// names `format: uri` also carries a `pattern`.
type UriValue = (String, String, bool);

fn uri_values(value: &Value, schema: &Json, path: &str, root: &Json, found: &mut Vec<UriValue>) {
    let schema = resolve(schema, root);
    let Some(map) = schema.as_object() else {
        return;
    };
    if is_uri_format(map) {
        if let Value::String(s) = value {
            found.push((path.to_owned(), s.clone(), map.contains_key("pattern")));
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(Json::Array(branches)) = map.get(keyword) {
            for branch in branches {
                uri_values(value, branch, path, root, found);
            }
        }
    }
    match value {
        Value::Object(items) => {
            if let Some(Json::Object(properties)) = map.get("properties") {
                for (key, item) in items {
                    if let Some(definition) = properties.get(key) {
                        let child = if path.is_empty() {
                            key.clone()
                        } else {
                            format!("{path}.{key}")
                        };
                        uri_values(item, definition, &child, root, found);
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(item_schema @ Json::Object(_)) = map.get("items") {
                for (index, item) in items.iter().enumerate() {
                    uri_values(item, item_schema, &format!("{path}[{index}]"), root, found);
                }
            }
        }
        _ => {}
    }
}

fn is_uri_format(map: &serde_json::Map<String, Json>) -> bool {
    map.get("format").and_then(Json::as_str) == Some("uri")
}

/// Whether a header contract states R14 by `pattern`: it has at least one
/// `format: uri` schema, and every one of them carries a `pattern`. Of the
/// bundled header contracts that is FHR 3.0, FHP 2.0 and FHGFF3 2.0
/// (v1.0.0), where a pattern on every link field enforces R14
/// (FAIR-bioHeaders-Specification docs/FORMAT.md R14). Earlier contracts
/// put a pattern only on `taxon.uri` and the ORCID `uri`, and leave
/// `relatedLink` and the other links without one; so do FHR 1 and FHT 1.0.
/// Only header contracts reach R14; the FHGM model contracts are never
/// passed to [`link_scheme_warnings`].
///
/// The answer is read from the selected contract's bytes, never from the
/// record's stated `schemaVersion` (specs/020 R-04). The engine decides it
/// once per compiled schema (`Schemas::states_r14_by_pattern`).
pub(crate) fn states_r14_by_pattern(schema: &Json) -> bool {
    fn walk(node: &Json, seen: &mut bool) -> bool {
        match node {
            Json::Object(map) => {
                if is_uri_format(map) {
                    if !map.contains_key("pattern") {
                        return false;
                    }
                    *seen = true;
                }
                map.values().all(|v| walk(v, seen))
            }
            Json::Array(items) => items.iter().all(|v| walk(v, seen)),
            _ => true,
        }
    }
    let mut seen = false;
    walk(schema, &mut seen) && seen
}

/// R14 warnings for `format: uri` values without an accepted link scheme.
///
/// `schema` is the selected contract. When that contract states R14 by
/// `pattern` (FHR 3.0, FHP 2.0, FHGFF3 2.0), a field whose schema carries a
/// `pattern` beside `format: uri` gets no warning: the pattern is the rule,
/// and a value it rejects already has its schema error (specs/020 T027).
/// Under every other contract each `format: uri` field is checked as
/// before, the patterned `taxon.uri` and ORCID `uri` of FHR 2.x, FHP and
/// FHGFF3 1.x included.
pub fn link_scheme_warnings(record: &Value, schema: &Json) -> Vec<Diagnostic> {
    link_warnings_under(record, schema, states_r14_by_pattern(schema))
}

/// [`link_scheme_warnings`] with the contract's [`states_r14_by_pattern`]
/// already decided (`by_pattern`).
pub(crate) fn link_warnings_under(
    record: &Value,
    schema: &Json,
    by_pattern: bool,
) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    uri_values(record, schema, "", schema, &mut found);
    let mut messages: Vec<String> = Vec::new();
    for (path, value, patterned) in found {
        if by_pattern && patterned {
            continue;
        }
        if let Some(problem) = link_problem(&value) {
            let message = format!(
                "{path} {problem}; links should use http or https (accepted: {}; docs/FORMAT.md R14)",
                LINK_SCHEMES.join(", ")
            );
            if !messages.contains(&message) {
                messages.push(message);
            }
        }
    }
    messages
        .into_iter()
        .map(|m| Diagnostic::new(Code::R14LinkScheme, m))
        .collect()
}

/// R11 warnings for FASTA header lines holding a raw `>` or `@`.
pub fn record_marker_warnings(lines: &[(Vec<u8>, u64)], prefix: &[u8]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (index, (line, number)) in lines.iter().enumerate() {
        let body = &line[prefix.len().min(line.len())..];
        let found: Vec<char> = ['>', '@']
            .into_iter()
            .filter(|c| body.contains(&(*c as u8)))
            .collect();
        if found.is_empty() {
            continue;
        }
        let raw = found
            .iter()
            .map(|c| format!("'{c}'"))
            .collect::<Vec<_>>()
            .join(" and ");
        let escaped = found
            .iter()
            .map(|c| if *c == '>' { "\\x3E" } else { "\\x40" })
            .collect::<Vec<_>>()
            .join(" and ");
        out.push(
            Diagnostic::new(
                Code::R11RecordMarker,
                format!(
                    "FHR header line {} contains a raw {raw}: kseq-based FASTA readers start a record there; write {escaped} \
                     in a double-quoted value instead (FAIR-bioHeaders-Specification docs/FORMAT.md R11)",
                    index + 1
                ),
            )
            .at_line(*number),
        );
    }
    out
}

/// The NCBI Taxonomy ID in a taxon URL or `##species` value: the digits
/// after `taxonomy:`, `/`, `?id=` or `&id=` (the toolkit's `_TAXON_ID`).
/// With `v1_forms` (the selected contract is FHGFF3 2.0) also the OBO PURL
/// `http(s)://purl.obolibrary.org/obo/NCBITaxon_<id>`, as
/// FAIR-bioHeaders-Specification docs/FHGFF3.md "Native directives" lists
/// (specs/020 R-07). An ITIS TSN (`search_value=`) is not an NCBI taxid.
fn taxon_id(value: Option<&str>, v1_forms: bool) -> Option<String> {
    let full = value?.trim();
    let text = full.strip_suffix('/').unwrap_or(full);
    let digits: String = text
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if digits.is_empty() {
        return None;
    }
    let before = &text[..text.len() - digits.len()];
    if before.ends_with("taxonomy:")
        || before.ends_with('/')
        || before.ends_with("?id=")
        || before.ends_with("&id=")
    {
        return Some(digits);
    }
    // The OBO PURL is anchored: the whole value, no trailing slash.
    let obo = OBO_TAXON
        .iter()
        .any(|prefix| full.strip_prefix(prefix) == Some(digits.as_str()));
    (v1_forms && obo).then_some(digits)
}

/// The OBO PURL forms of an NCBI taxid (FHR 3.0, FHP and FHGFF3 2.0).
const OBO_TAXON: [&str; 2] = [
    "http://purl.obolibrary.org/obo/NCBITaxon_",
    "https://purl.obolibrary.org/obo/NCBITaxon_",
];

/// The ITIS `taxon.uri` form the v1.0.0 contracts accept (FHR 3.0, FHP and
/// FHGFF3 2.0).
const ITIS_TAXON: &str =
    "https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value=";

/// Whether a taxon URL is the ITIS form exactly: the prefix, then a TSN
/// `[1-9][0-9]*` to the end of the trimmed value. Anything else is not ITIS.
fn is_itis(value: &str) -> bool {
    value.trim().strip_prefix(ITIS_TAXON).is_some_and(|tsn| {
        tsn.bytes()
            .next()
            .is_some_and(|b| (b'1'..=b'9').contains(&b))
            && tsn.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Whether the selected contract file is FHGFF3 2.0 or a later major, under
/// which the `##species` comparison reads the v1.0.0 taxon forms.
pub fn v1_taxon_forms(schema_file: &str) -> bool {
    schema_file
        .strip_prefix("fhgff3-")
        .and_then(|rest| rest.split('.').next())
        .filter(|major| !major.is_empty() && major.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|major| major.parse::<u64>().ok())
        .is_some_and(|major| major >= 2)
}

/// FHGFF3 header vs native directive warnings (never errors).
///
/// `v1_forms` is true only when the selected contract is FHGFF3 2.0
/// ([`v1_taxon_forms`]). Then the OBO PURL yields its taxid, and an ITIS
/// `taxon.uri` has no NCBI taxid, so `##species` is not compared with it
/// and no warning is given (docs/FHGFF3.md, Native directives; specs/020
/// FR-011). Otherwise the comparison is the toolkit's `cross_check`
/// unchanged: earlier contracts do not allow these forms.
pub fn directive_warnings(
    record: &Value,
    directives: &[(String, String)],
    v1_forms: bool,
) -> Vec<Diagnostic> {
    let get = |name: &str| {
        directives
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    };
    let mut messages = Vec::new();
    if let (Some(taxon @ Value::Object(_)), Some(species)) = (record.get("taxon"), get("##species"))
    {
        let uri = taxon.get("uri").and_then(Value::as_str);
        let itis = v1_forms && uri.is_some_and(is_itis);
        match (taxon_id(uri, v1_forms), taxon_id(Some(species), v1_forms)) {
            _ if itis => {}
            (Some(header), Some(native)) if header != native => messages.push(format!(
                "taxon {} (taxonomy ID {header}) differs from ##species {species} (taxonomy ID {native})",
                uri.unwrap_or("None")
            )),
            (Some(_), Some(_)) => {}
            _ => messages.push(format!(
                "taxon not compared with ##species {species} (no NCBI Taxonomy ID found in one of them)"
            )),
        }
    }
    let reference = record
        .get("genomeReference")
        .filter(|v| matches!(v, Value::Object(_)));
    // Python compares any non-None value: a non-string never equals the
    // directive's text and is shown as Python's str() shows it.
    let shown = |v: &Value| match v {
        Value::String(s) => (s.clone(), true),
        other => (crate::schema::py_value_repr(other), false),
    };
    let mut accession = reference
        .and_then(|r| r.get("accession"))
        .filter(|v| !matches!(v, Value::Null))
        .map(shown);
    if accession.is_none() {
        if let Some(Value::Array(items)) = record.get("derivedFrom") {
            let annotates: Vec<&Value> = items
                .iter()
                .filter(|i| {
                    matches!(i, Value::Object(_))
                        && i.get("relationship").and_then(Value::as_str) == Some("annotates")
                })
                .collect();
            let with_checksum: Vec<&Value> = annotates
                .iter()
                .copied()
                .filter(|i| i.get("checksum").is_some_and(|c| *c != Value::Null))
                .collect();
            let candidates = if with_checksum.is_empty() {
                annotates
            } else {
                with_checksum
            };
            for item in candidates {
                if let Some(name) = item
                    .get("accessionID")
                    .and_then(|a| a.get("name"))
                    .and_then(Value::as_str)
                {
                    accession = Some((name.to_owned(), true));
                    break;
                }
            }
        }
    }
    if let (Some((accession, is_text)), Some(native)) = (accession, get("#!genome-build-accession"))
    {
        let stripped = strip_accession_prefix(native);
        if !is_text || stripped != accession {
            messages.push(format!(
                "genome accession {accession} differs from #!genome-build-accession {native}"
            ));
        }
    }
    if let Some((name, is_text)) = reference
        .and_then(|r| r.get("assemblyName"))
        .filter(|v| !matches!(v, Value::Null))
        .map(shown)
    {
        for directive in ["##genome-build", "#!genome-build"] {
            if let Some(value) = get(directive) {
                let build = value.split_whitespace().last().unwrap_or("");
                if !is_text || build != name {
                    messages.push(format!(
                        "assemblyName {name} differs from {directive} {value}"
                    ));
                }
            }
        }
    }
    messages
        .into_iter()
        .map(|m| Diagnostic::new(Code::G2DirectiveMismatch, m))
        .collect()
}

/// `^[A-Za-z][A-Za-z0-9_]*:(?=\S)` removed.
fn strip_accession_prefix(value: &str) -> &str {
    let bytes = value.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
        return value;
    }
    let end = bytes
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .unwrap_or(bytes.len());
    if bytes.get(end) == Some(&b':')
        && value[end + 1..]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace())
    {
        &value[end + 1..]
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_problems() {
        assert_eq!(link_problem("https://example.org/x"), None);
        assert_eq!(link_problem("doi:10.1/x"), None);
        assert_eq!(
            link_problem("javascript:alert(1)").unwrap(),
            "uses the URI scheme 'javascript'"
        );
        assert_eq!(
            link_problem("https:/x").unwrap(),
            "is not an absolute https URL"
        );
        assert_eq!(link_problem("no scheme").unwrap(), "is not an absolute URI");
    }

    #[test]
    fn taxon_ids() {
        for v1 in [false, true] {
            assert_eq!(
                taxon_id(Some("https://identifiers.org/taxonomy:9606"), v1).as_deref(),
                Some("9606")
            );
            assert_eq!(
                taxon_id(
                    Some("https://www.ncbi.nlm.nih.gov/Taxonomy/Browser/wwwtax.cgi?id=9606"),
                    v1
                )
                .as_deref(),
                Some("9606")
            );
            assert_eq!(taxon_id(Some("Homo sapiens"), v1), None);
        }
    }

    const ITIS: &str =
        "https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value=180092";

    /// specs/020 T026: under the FHGFF3 2.0 contract every NCBI form of the
    /// v1.0.0 `taxon.uri` pattern yields its taxid; ITIS yields none. Under
    /// earlier contracts the OBO PURL yields none, as on main.
    #[test]
    fn taxon_ids_v100_forms() {
        for uri in [
            "https://identifiers.org/taxonomy:9606",
            "https://www.ncbi.nlm.nih.gov/Taxonomy/Browser/wwwtax.cgi?id=9606",
            "https://www.ncbi.nlm.nih.gov/datasets/taxonomy/9606/",
        ] {
            for v1 in [false, true] {
                assert_eq!(taxon_id(Some(uri), v1).as_deref(), Some("9606"), "{uri}");
            }
        }
        for uri in [
            "http://purl.obolibrary.org/obo/NCBITaxon_9606",
            "https://purl.obolibrary.org/obo/NCBITaxon_9606",
            " https://purl.obolibrary.org/obo/NCBITaxon_9606 ",
        ] {
            assert_eq!(taxon_id(Some(uri), true).as_deref(), Some("9606"), "{uri}");
            assert_eq!(taxon_id(Some(uri), false), None, "{uri}");
        }
        // N1: the OBO form is anchored on the PURL host and path.
        for uri in [
            "https://example.org/NCBITaxon_9606",
            "ftp://purl.obolibrary.org/obo/NCBITaxon_9606",
            "https://purl.obolibrary.org/obo/NCBITaxon_9606/",
            "https://purl.obolibrary.org/obo/NCBITaxon_",
            "NCBITaxon_9606",
        ] {
            assert_eq!(taxon_id(Some(uri), true), None, "{uri}");
        }
        assert_eq!(taxon_id(Some(ITIS), true), None);
        assert_eq!(taxon_id(Some(ITIS), false), None);
    }

    /// L3: ITIS is the exact prefix and a TSN `[1-9][0-9]*` to the end.
    #[test]
    fn itis_is_anchored() {
        assert!(is_itis(ITIS));
        assert!(is_itis(&format!(" {ITIS}\t")));
        assert!(!is_itis(""));
        assert!(!is_itis("abc"));
        assert!(!is_itis(ITIS.trim_end_matches(char::is_numeric)));
        assert!(!is_itis(&ITIS.replace("=180092", "=0180092")));
        assert!(!is_itis(&ITIS.replace("=180092", "=abc")));
        assert!(!is_itis(&format!("{ITIS}&id=9606")));
        assert!(!is_itis(&format!("{ITIS}/")));
        assert!(!is_itis(&ITIS.replace("https:", "http:")));
    }

    #[test]
    fn v1_taxon_forms_by_contract_file() {
        for file in ["fhgff3-2.0.json", "fhgff3-2.1.json", "fhgff3-10.0.json"] {
            assert!(v1_taxon_forms(file), "{file}");
        }
        for file in [
            "fhgff3-1.2.json",
            "fhgff3-1.0.json",
            "fhr-3.0.json",
            "fhp-2.0.json",
            "fhgff3-.json",
            "fhgff3-x.0.json",
            "",
        ] {
            assert!(!v1_taxon_forms(file), "{file}");
        }
    }

    fn species_warnings(record: &str, species: &str, v1: bool) -> Vec<String> {
        let record = crate::json::load(
            record,
            crate::yaml::YamlLimits {
                nodes: 100,
                depth: 16,
                scalar_bytes: 1000,
            },
        )
        .unwrap()
        .value
        .unwrap();
        let directives = vec![("##species".to_owned(), species.to_owned())];
        directive_warnings(&record, &directives, v1)
            .into_iter()
            .map(|d| d.message)
            .collect()
    }

    fn taxon_record(uri: &str) -> String {
        format!(r#"{{"schemaVersion": "2.0", "taxon": {{"name": "x", "uri": "{uri}"}}}}"#)
    }

    fn not_compared(species: &str) -> Vec<String> {
        vec![format!(
            "taxon not compared with ##species {species} (no NCBI Taxonomy ID found in one of them)"
        )]
    }

    /// specs/020 T026: under the FHGFF3 2.0 contract `##species` is compared
    /// by taxid across the forms and an ITIS `taxon.uri` skips the
    /// comparison silently; otherwise main's behaviour stands.
    #[test]
    fn species_cross_check_v100_forms() {
        let ncbi = "https://identifiers.org/taxonomy:9606";
        let mouse = "https://identifiers.org/taxonomy:10090";
        for uri in [
            "http://purl.obolibrary.org/obo/NCBITaxon_9606",
            "https://purl.obolibrary.org/obo/NCBITaxon_9606",
            "https://www.ncbi.nlm.nih.gov/Taxonomy/Browser/wwwtax.cgi?id=9606",
            "https://www.ncbi.nlm.nih.gov/datasets/taxonomy/9606/",
        ] {
            let record = taxon_record(uri);
            assert_eq!(
                species_warnings(&record, ncbi, true),
                Vec::<String>::new(),
                "{uri}"
            );
            assert_eq!(
                species_warnings(&record, mouse, true),
                vec![format!(
                    "taxon {uri} (taxonomy ID 9606) differs from ##species \
                     {mouse} (taxonomy ID 10090)"
                )],
                "{uri}"
            );
            // An OBO `##species` is read too.
            assert_eq!(
                species_warnings(
                    &taxon_record(ncbi),
                    "https://purl.obolibrary.org/obo/NCBITaxon_9606",
                    true
                ),
                Vec::<String>::new()
            );
        }
        // Not the 2.0 contract: the OBO forms are not read, on either side.
        for uri in [
            "http://purl.obolibrary.org/obo/NCBITaxon_9606",
            "https://purl.obolibrary.org/obo/NCBITaxon_9606",
        ] {
            assert_eq!(
                species_warnings(&taxon_record(uri), ncbi, false),
                not_compared(ncbi)
            );
            assert_eq!(
                species_warnings(&taxon_record(ncbi), uri, false),
                not_compared(uri)
            );
        }
        // ITIS: skipped silently under the 2.0 contract only.
        assert_eq!(
            species_warnings(&taxon_record(ITIS), ncbi, true),
            Vec::<String>::new()
        );
        assert_eq!(
            species_warnings(&taxon_record(ITIS), ncbi, false),
            not_compared(ncbi)
        );
        // L3: a value that is not exactly the ITIS form takes the normal
        // path; a trailing `&id=` is then read as an NCBI taxid.
        for v1 in [true, false] {
            for uri in [
                ITIS.trim_end_matches(char::is_numeric).to_owned(),
                ITIS.replace("=180092", "=0180092"),
                "".to_owned(),
                "abc".to_owned(),
            ] {
                assert_eq!(
                    species_warnings(&taxon_record(&uri), ncbi, v1),
                    not_compared(ncbi),
                    "{uri} {v1}"
                );
            }
            let with_id = format!("{ITIS}&id=9606");
            assert_eq!(
                species_warnings(&taxon_record(&with_id), ncbi, v1),
                Vec::<String>::new(),
                "{v1}"
            );
            assert_eq!(
                species_warnings(&taxon_record(&with_id), mouse, v1),
                vec![format!(
                    "taxon {with_id} (taxonomy ID 9606) differs from ##species \
                     {mouse} (taxonomy ID 10090)"
                )],
                "{v1}"
            );
        }
        // An ITIS value in `##species` itself is still not compared.
        assert_eq!(
            species_warnings(&taxon_record(ncbi), ITIS, true),
            not_compared(ITIS)
        );
    }

    #[test]
    fn non_string_reference_values_are_compared_as_python_does() {
        let record = crate::json::load(
            r#"{"genomeReference": {"accession": 40, "assemblyName": false}}"#,
            crate::yaml::YamlLimits {
                nodes: 100,
                depth: 16,
                scalar_bytes: 1000,
            },
        )
        .unwrap()
        .value
        .unwrap();
        let directives = vec![
            (
                "#!genome-build-accession".to_owned(),
                "NCBI_Assembly:40".to_owned(),
            ),
            ("##genome-build".to_owned(), "NCBI False".to_owned()),
        ];
        let messages: Vec<String> = directive_warnings(&record, &directives, false)
            .into_iter()
            .map(|d| d.message)
            .collect();
        assert_eq!(
            messages,
            [
                "genome accession 40 differs from #!genome-build-accession NCBI_Assembly:40",
                "assemblyName False differs from ##genome-build NCBI False",
            ]
        );
    }

    fn record(json: &str) -> Value {
        crate::json::load(
            json,
            crate::yaml::YamlLimits {
                nodes: 100,
                depth: 16,
                scalar_bytes: 1000,
            },
        )
        .unwrap()
        .value
        .unwrap()
    }

    fn link_messages(record_json: &str, schema: &Json) -> Vec<String> {
        link_scheme_warnings(&record(record_json), schema)
            .into_iter()
            .map(|d| d.message)
            .collect()
    }

    /// specs/020 T027: of the bundled contracts, exactly the v1.0.0 majors
    /// (FHR 3.0, FHP 2.0, FHGFF3 2.0) state R14 by `pattern`. The earlier
    /// ones carry a pattern on `taxon.uri` and the ORCID `uri` only, and
    /// FHT 1.0 leaves its links without one.
    #[test]
    fn r14_by_pattern_exactly_in_the_v100_majors() {
        for (file, bytes) in fair_bioheaders_tools_bundles::SCHEMAS {
            let schema: Json = serde_json::from_slice(bytes).unwrap();
            let expected = matches!(*file, "fhr-3.0.json" | "fhp-2.0.json" | "fhgff3-2.0.json");
            assert_eq!(states_r14_by_pattern(&schema), expected, "{file}");
        }
        assert!(!states_r14_by_pattern(&serde_json::json!({})));
        assert!(!states_r14_by_pattern(
            &serde_json::json!({"pattern": "^a$"})
        ));
        // The FHGM model contracts pattern their links too, but nothing
        // calls `link_scheme_warnings` with an FHGM schema: R14 is checked
        // for header contracts only. Pinned so a change is noticed.
        for (file, bytes) in fair_bioheaders_tools_bundles::FHGM_FILES {
            let schema: Json = serde_json::from_slice(bytes).unwrap();
            let expected = matches!(
                *file,
                "schemas/fhgm-model-0.1.json" | "schemas/fhgm-model-draft.json"
            );
            assert_eq!(states_r14_by_pattern(&schema), expected, "{file}");
        }
    }

    /// Every `pattern` beside `format: uri` in a schema (after `$ref`).
    fn uri_patterns(node: &Json, root: &Json, out: &mut Vec<String>) {
        match node {
            Json::Object(map) => {
                if let Some(target) = resolve(node, root).as_object() {
                    if is_uri_format(target) {
                        if let Some(Json::String(p)) = target.get("pattern") {
                            if !out.contains(p) {
                                out.push(p.clone());
                            }
                        }
                    }
                }
                map.values().for_each(|v| uri_patterns(v, root, out));
            }
            Json::Array(items) => items.iter().for_each(|v| uri_patterns(v, root, out)),
            _ => {}
        }
    }

    /// specs/020 P5 review M2: skipping the warning loses nothing. Under
    /// each contract that states R14 by pattern, every value `link_problem`
    /// flags is rejected by every pattern beside `format: uri`, so the
    /// schema error always takes the warning's place.
    #[test]
    fn gated_patterns_reject_every_flagged_link() {
        let probes = [
            "javascript:void(0)",
            "JavaScript:alert(1)",
            "data:text/html,x",
            "vbscript:x",
            "file:///etc/passwd",
            "mailto:a@example.org",
            "no scheme",
            "example.org/x",
            "",
            ":x",
            "https:",
            "http:x",
            "https:/x",
            "https:///x",
            "HTTPS:///x",
            "ftp:////x",
            "https://example.org/a b",
            "https://example.org/\n",
            "https://example.org/\t",
            "https://example.org/\u{85}",
            "https://example.org/\u{a0}",
            "https://example.org/\u{200e}",
            "https://example.org/\u{202e}",
            "https://example.org/\u{2066}",
            "https://example.org/\u{3000}",
            "https://example.org/\u{7f}",
            "https://example.org/\u{9f}",
            "https://example.org/\u{1c}",
            " https://example.org/",
            "https://example.org/ ",
            "doi:10.1000/x y",
            "urn:\u{2028}",
        ];
        let mut flagged = 0;
        for file in ["fhr-3.0.json", "fhp-2.0.json", "fhgff3-2.0.json"] {
            let schema: Json =
                serde_json::from_slice(fair_bioheaders_tools_bundles::schema(file).unwrap())
                    .unwrap();
            assert!(states_r14_by_pattern(&schema), "{file}");
            let mut patterns = Vec::new();
            uri_patterns(&schema, &schema, &mut patterns);
            assert!(patterns.len() >= 3, "{file}: {patterns:?}");
            for source in &patterns {
                let re = regress::Regex::with_flags(source, "u").unwrap();
                for probe in probes {
                    if link_problem(probe).is_none() {
                        continue;
                    }
                    flagged += 1;
                    assert!(
                        re.find(probe).is_none(),
                        "{file}: {source:?} accepts {probe:?}, which R14 flags"
                    );
                }
            }
        }
        assert!(flagged > 0);
    }

    /// T027: under a contract that states R14 by `pattern`, a patterned
    /// `format: uri` field gets no warning (its schema error stands alone);
    /// a `format: uri` field without a pattern there would still be warned
    /// about, and so is every field of a contract that does not.
    #[test]
    fn link_warnings_skip_patterned_fields_only_where_the_contract_states_r14() {
        let patterned = serde_json::json!({
            "properties": {
                "link": {"type": "string", "format": "uri", "pattern": "^https://"},
                "ref": {"$ref": "#/$defs/link"},
            },
            "$defs": {"link": {"format": "uri", "pattern": "^https://"}},
        });
        let bad = r#"{"link": "javascript:void(0)", "ref": "https:///x"}"#;
        assert_eq!(link_messages(bad, &patterned), Vec::<String>::new());
        // One `format: uri` without a pattern: the contract no longer states
        // R14 by pattern, so every field is checked as before.
        let mixed = serde_json::json!({
            "properties": {
                "link": {"type": "string", "format": "uri", "pattern": "^https://"},
                "ref": {"$ref": "#/$defs/link"},
                "plain": {"format": "uri"},
            },
            "$defs": {"link": {"format": "uri", "pattern": "^https://"}},
        });
        let r14 = "links should use http or https (accepted: http, https, ftp, urn, doi, info; docs/FORMAT.md R14)";
        assert_eq!(
            link_messages(
                r#"{"link": "javascript:void(0)", "ref": "https:///x", "plain": "data:x"}"#,
                &mixed
            ),
            vec![
                format!("link uses the URI scheme 'javascript'; {r14}"),
                format!("ref is not an absolute https URL; {r14}"),
                format!("plain uses the URI scheme 'data'; {r14}"),
            ]
        );
    }

    /// T027 with the bundled bytes: FHR 3.0 gives no R14 warning for any of
    /// its link fields or `taxon.uri`; FHR 2.1 keeps every warning, the
    /// patterned `taxon.uri` included.
    #[test]
    fn link_warnings_by_bundled_fhr_contract() {
        let contract = |file: &str| -> Json {
            serde_json::from_slice(fair_bioheaders_tools_bundles::schema(file).unwrap()).unwrap()
        };
        let bad = r#"{
            "taxon": {"name": "x", "uri": "javascript:void(0)"},
            "relatedLink": ["javascript:void(0)", "https:///x", "http://?q", "https://\u00e9x.example/"],
            "assemblyProtocol": "data:x",
            "accessionID": {"url": "file:///etc/passwd"},
            "assemblySoftware": [{"name": "s", "uri": "vbscript:x"}]
        }"#;
        assert_eq!(
            link_messages(bad, &contract("fhr-3.0.json")),
            Vec::<String>::new()
        );
        let r14 = "links should use http or https (accepted: http, https, ftp, urn, doi, info; docs/FORMAT.md R14)";
        let mut got = link_messages(bad, &contract("fhr-2.1.json"));
        got.sort();
        let mut expected = vec![
            format!("taxon.uri uses the URI scheme 'javascript'; {r14}"),
            format!("relatedLink[0] uses the URI scheme 'javascript'; {r14}"),
            format!("relatedLink[1] is not an absolute https URL; {r14}"),
            format!("assemblyProtocol uses the URI scheme 'data'; {r14}"),
            format!("accessionID.url uses the URI scheme 'file'; {r14}"),
            format!("assemblySoftware[0].uri uses the URI scheme 'vbscript'; {r14}"),
        ];
        expected.sort();
        // `http://?q` and the non-ASCII host have an accepted scheme, `//`
        // and a first authority character other than `/`: no 2.x warning.
        assert_eq!(got, expected);
    }
}
