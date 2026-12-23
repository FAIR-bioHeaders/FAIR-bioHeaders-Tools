// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Family predicates outside JSON Schema: container pairing (R17), link
//! schemes (R14 warnings), FASTA record markers (R11 warnings, errors for
//! records that state FHR 3.0 or FHP 2.0 or later) and FHGFF3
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

/// R11 warnings for FASTA header lines holding a raw `>` or `@`: the
/// released (0.1.0 to 0.10.0) public function, kept as a shim over
/// [`record_markers`] with no error keying, so existing callers build and
/// get the same `R11.record-marker` warnings (review thread #378).
#[deprecated(
    since = "0.11.0",
    note = "use `record_markers(lines, prefix, None)`; `record_markers` also gives the \
            R11.raw-record-marker error for records that state FHR 3.0 or FHP 2.0"
)]
pub fn record_marker_warnings(lines: &[(Vec<u8>, u64)], prefix: &[u8]) -> Vec<Diagnostic> {
    record_markers(lines, prefix, None)
}

/// R11 for FASTA header lines holding a raw `>` or `@`, one diagnostic per
/// line. With `error`, the header type selection reports for a record that
/// states FHR 3.0 or FHP 2.0 or later
/// ([`crate::selection::Selector::raw_marker_is_error`]), it is the
/// `R11.raw-record-marker` error, whose advice follows where the character
/// sits ([`marker_places`]); otherwise the `R11.record-marker` warning,
/// whose text is unchanged. The raw line counts, YAML syntax and comments
/// included; `lines` are the FH header lines only.
pub fn record_markers(
    lines: &[(Vec<u8>, u64)],
    prefix: &[u8],
    error: Option<&str>,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut state = LineState::default();
    for (index, (line, number)) in lines.iter().enumerate() {
        let body = &line[prefix.len().min(line.len())..];
        let places = match error {
            Some(_) => marker_places(body, &mut state),
            None => Vec::new(),
        };
        let found: Vec<char> = ['>', '@']
            .into_iter()
            .filter(|c| body.contains(&(*c as u8)))
            .collect();
        if found.is_empty() {
            continue;
        }
        let raw = quoted(&found);
        let message = match error {
            None => format!(
                "FHR header line {} contains a raw {raw}: kseq-based FASTA readers start a record there; write {} \
                 in a double-quoted value instead (FAIR-bioHeaders-Specification docs/FORMAT.md R11)",
                index + 1,
                escaped(&found)
            ),
            Some(header_type) => format!(
                "{header_type} header line {} contains a raw {raw}: kseq-based FASTA readers start a record there; {} \
                 (an error from FHR 3.0 and FHP 2.0; FAIR-bioHeaders-Specification docs/FORMAT.md R11)",
                index + 1,
                marker_advice(&places, &found)
            ),
        };
        let code = if error.is_some() {
            Code::R11RawRecordMarker
        } else {
            Code::R11RecordMarker
        };
        out.push(Diagnostic::new(code, message).at_line(*number));
    }
    out
}

/// `'>' and '@'`.
fn quoted(chars: &[char]) -> String {
    chars
        .iter()
        .map(|c| format!("'{c}'"))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// `\x3E and \x40`.
fn escaped(chars: &[char]) -> String {
    chars
        .iter()
        .map(|c| if *c == '>' { "\\x3E" } else { "\\x40" })
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Where a raw `>` or `@` sits on an FH header line, for the R11 error's
/// advice (FORMAT.md R11: escape it in a double-quoted value, write long
/// text as a literal block or a quoted scalar, remove it from comments).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MarkerPlace {
    /// The `>` of a folded block scalar indicator (`key: >`, `>-`, `>+`,
    /// `>2`).
    Folded,
    /// A line of a block scalar's content, where escapes do not apply.
    BlockContent,
    /// Any other place before a comment: a value or other YAML syntax.
    Value,
    /// A YAML comment (a `#` that starts a comment, before the character).
    Comment,
}

/// What the scan of earlier header lines leaves open.
#[derive(Default)]
struct LineState {
    /// The column a block scalar's content must be indented beyond.
    block_parent: Option<usize>,
    /// An open quoted scalar (`"` or `'`) continuing onto this line.
    quote: Option<u8>,
    /// The column of a key (or `-`) whose value is empty on its own line,
    /// so the next line may hold that value's block scalar header.
    pending: Option<usize>,
}

/// The place of each raw `>`/`@` on one header line's YAML text, in order.
/// A light line scan, not a YAML parse: it tracks quoted scalars (which
/// may span lines), flow collections on the line, comments, tags and
/// anchors before a block scalar header, the header itself (also on its
/// own line after a key with an empty value) and the content lines
/// indented beyond the key or `-` that holds it. Known limits: a flow
/// collection spanning lines is not tracked (a quote at the start of a
/// continuation line still opens), and the decision to report R11 never
/// depends on this scan, only the advice does.
fn marker_places(body: &[u8], state: &mut LineState) -> Vec<(char, MarkerPlace)> {
    let mut end = body.len();
    while end > 0 && matches!(body[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    let body = &body[..end];
    let markers = |place: &dyn Fn(usize) -> MarkerPlace| -> Vec<(char, MarkerPlace)> {
        body.iter()
            .enumerate()
            .filter(|(_, b)| matches!(b, b'>' | b'@'))
            .map(|(i, b)| (*b as char, place(i)))
            .collect()
    };
    let space = |b: u8| matches!(b, b' ' | b'\t');
    let indent = body.iter().take_while(|b| **b == b' ').count();
    if let Some(parent) = state.block_parent {
        if body.iter().all(|b| space(*b)) || indent > parent {
            return markers(&|_| MarkerPlace::BlockContent);
        }
        state.block_parent = None;
    }
    let pending = state.pending.take();
    // The node start, after any `- ` sequence entries.
    let mut node = indent;
    let mut dash = None;
    if state.quote.is_none() {
        while body.get(node) == Some(&b'-') && body.get(node + 1).is_none_or(|b| space(*b)) {
            dash = Some(node);
            node += 1;
            while body.get(node).is_some_and(|b| space(*b)) {
                node += 1;
            }
        }
    }
    // Whether a scalar may start at `j`: the node start, after a mapping
    // `: `, after `[`, `{` or (inside a flow collection) `,`, or after a
    // tag or anchor token that itself stands where a scalar may start.
    fn scalar_start(body: &[u8], node: usize, depth: usize, j: usize) -> bool {
        let space = |b: u8| matches!(b, b' ' | b'\t');
        if j == node {
            return true;
        }
        let Some(k) = body[..j].iter().rposition(|b| !space(*b)) else {
            return false;
        };
        match body[k] {
            b'[' | b'{' | b',' => depth > 0,
            b':' => k + 1 < j,
            _ => {
                let token = body[..=k]
                    .iter()
                    .rposition(|b| space(*b))
                    .map_or(0, |p| p + 1);
                k + 1 < j
                    && matches!(body[token], b'!' | b'&')
                    && scalar_start(body, node, depth, token)
            }
        }
    }
    let mut quote = state.quote;
    let mut depth = 0usize;
    let mut comment = None;
    let mut colon = None;
    let mut j = if quote.is_some() { 0 } else { node };
    while j < body.len() {
        let b = body[j];
        match quote {
            Some(b'"') => {
                if b == b'\\' {
                    j += 2;
                    continue;
                }
                if b == b'"' {
                    quote = None;
                }
            }
            Some(_) => {
                if b == b'\'' {
                    if body.get(j + 1) == Some(&b'\'') {
                        j += 2;
                        continue;
                    }
                    quote = None;
                }
            }
            None => {
                if b == b'#' && (j == 0 || space(body[j - 1])) {
                    comment = Some(j);
                    break;
                }
                if matches!(b, b'"' | b'\'') && scalar_start(body, node, depth, j) {
                    quote = Some(b);
                } else if matches!(b, b'[' | b'{') && scalar_start(body, node, depth, j) {
                    depth += 1;
                } else if matches!(b, b']' | b'}') && depth > 0 {
                    depth -= 1;
                } else if b == b':' && colon.is_none() && body.get(j + 1).is_none_or(|b| space(*b))
                {
                    colon = Some(j + 1);
                }
            }
        }
        j += 1;
    }
    let started_in_quote = state.quote.is_some();
    state.quote = quote;
    let mut folded = None;
    if !started_in_quote {
        let value_end = comment.unwrap_or(body.len());
        let skip_space = |mut v: usize| {
            while v < value_end && space(body[v]) {
                v += 1;
            }
            v
        };
        let mut v = skip_space(colon.unwrap_or(node));
        // Tags and anchors before the value (`!!str >`, `&x |`).
        while v < value_end && matches!(body[v], b'!' | b'&') {
            while v < value_end && !space(body[v]) {
                v += 1;
            }
            v = skip_space(v);
        }
        // A block scalar header: `|` or `>`, at most one indentation
        // indicator (1-9) and one chomping indicator (`+`/`-`) in either
        // order, then only a comment. A line with neither a key nor a `-`
        // is a header only after a key or `-` with an empty value (not a
        // plain scalar's continuation line that is only `>`).
        let parent = match (colon, dash, pending) {
            (Some(_), _, _) => Some(node),
            (None, Some(d), _) => Some(d),
            (None, None, pending) => pending,
        };
        let indicators = |from: usize| -> bool {
            let mut k = from;
            while k < value_end && !space(body[k]) {
                k += 1;
            }
            let run = &body[from..k];
            let chomp = run.iter().filter(|b| matches!(b, b'+' | b'-')).count();
            let digits = run.iter().filter(|b| matches!(b, b'1'..=b'9')).count();
            chomp <= 1 && digits <= 1 && chomp + digits == run.len() && skip_space(k) == value_end
        };
        let header = v < value_end
            && matches!(body[v], b'|' | b'>')
            && indicators(v + 1)
            && parent.is_some();
        if header {
            if body[v] == b'>' {
                folded = Some(v);
            }
            state.block_parent = parent;
        } else if quote.is_none() && skip_space(colon.unwrap_or(node)) == value_end {
            // A key or `-` whose value is empty here: the next line may
            // hold its block scalar header.
            if colon.is_some() {
                state.pending = Some(node);
            } else if let Some(d) = dash {
                state.pending = Some(d);
            }
        }
    }
    markers(&|i| {
        if comment.is_some_and(|c| i > c) {
            MarkerPlace::Comment
        } else if folded == Some(i) {
            MarkerPlace::Folded
        } else {
            MarkerPlace::Value
        }
    })
}

/// The R11 error's advice for the places on one line, in the order
/// folded, block content, value, comment; `found` (the line's markers)
/// gives the value advice should `places` be empty.
fn marker_advice(places: &[(char, MarkerPlace)], found: &[char]) -> String {
    // Every marked line has places; should the scan ever miss one, the
    // general advice still applies.
    debug_assert!(!places.is_empty());
    if places.is_empty() {
        return format!("write {} in a double-quoted value instead", escaped(found));
    }
    let mut kinds: Vec<MarkerPlace> = places.iter().map(|(_, p)| *p).collect();
    kinds.sort();
    kinds.dedup();
    kinds
        .into_iter()
        .map(|kind| {
            let chars: Vec<char> = ['>', '@']
                .into_iter()
                .filter(|c| places.iter().any(|(m, p)| m == c && *p == kind))
                .collect();
            match kind {
                MarkerPlace::Folded => "write the value as a literal block ('|') or a quoted scalar, \
                     not a folded block scalar ('>')"
                    .to_owned(),
                MarkerPlace::BlockContent => format!(
                    "a block scalar cannot escape {}: write the value as a double-quoted scalar with {} instead",
                    quoted(&chars),
                    escaped(&chars)
                ),
                MarkerPlace::Value => {
                    format!("write {} in a double-quoted value instead", escaped(&chars))
                }
                MarkerPlace::Comment => {
                    format!("remove {} from the YAML comment", quoted(&chars))
                }
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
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

/// The ITIS TSN in a taxon URL of the ITIS form exactly: the prefix, then a
/// TSN `[1-9][0-9]*` to the end of the trimmed value. Anything else is not
/// ITIS. The v1.0.0 contracts accept this one ITIS form only.
fn itis_tsn(value: &str) -> Option<&str> {
    value.trim().strip_prefix(ITIS_TAXON).filter(|tsn| {
        tsn.bytes()
            .next()
            .is_some_and(|b| (b'1'..=b'9').contains(&b))
            && tsn.bytes().all(|b| b.is_ascii_digit())
    })
}

/// The taxonomy authority of an identifier read under the v1.0.0 forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Authority {
    Ncbi,
    Itis,
}

impl Authority {
    /// The identifier's name in the same-authority mismatch warning (the
    /// NCBI wording is the toolkit's `cross_check` unchanged).
    fn id_label(self) -> &'static str {
        match self {
            Authority::Ncbi => "taxonomy ID",
            Authority::Itis => "ITIS TSN",
        }
    }

    /// The identifier's full name in the mixed-authority warning. This one
    /// says "NCBI Taxonomy ID" where `id_label` says "taxonomy ID": the
    /// same-authority NCBI message is the Python toolkit's `cross_check`
    /// text, kept byte-identical for parity, while the mixed message is new
    /// and must name both authorities to be understood.
    fn id_name(self) -> &'static str {
        match self {
            Authority::Ncbi => "NCBI Taxonomy ID",
            Authority::Itis => "ITIS TSN",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Authority::Ncbi => "NCBI Taxonomy",
            Authority::Itis => "ITIS",
        }
    }
}

/// The authority and identifier of a taxon URL or `##species` value under
/// the v1.0.0 forms: an exact ITIS URL gives its TSN, any NCBI form its
/// taxid. A value that starts with the ITIS prefix but is not exactly the
/// ITIS form (`...search_value=1&id=9606`) is neither: it is not read as an
/// NCBI taxid. ITIS and NCBI numbers are never mapped onto each other.
fn v1_taxon(value: Option<&str>) -> Option<(Authority, String)> {
    let value = value?;
    if let Some(tsn) = itis_tsn(value) {
        return Some((Authority::Itis, tsn.to_owned()));
    }
    if value.trim().starts_with(ITIS_TAXON) {
        return None;
    }
    taxon_id(Some(value), true).map(|id| (Authority::Ncbi, id))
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
/// URL its TSN: two ITIS TSNs are compared as two NCBI taxids are, while an
/// ITIS TSN next to an NCBI taxid is reported as not directly comparable,
/// even when the digits coincide; no ITIS-NCBI mapping is inferred
/// (specs/020 FR-011, T026b; Tools#362). Otherwise the comparison is the
/// toolkit's `cross_check` unchanged: earlier contracts do not allow these
/// forms.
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
        let shown = uri.unwrap_or("None");
        if v1_forms {
            match (v1_taxon(uri), v1_taxon(Some(species))) {
                (Some((a, header)), Some((b, native))) if a == b => {
                    if header != native {
                        let label = a.id_label();
                        messages.push(format!(
                            "taxon {shown} ({label} {header}) differs from ##species {species} ({label} {native})"
                        ));
                    }
                }
                (Some((a, header)), Some((b, native))) => messages.push(format!(
                    "taxon {shown} ({} {header}) and ##species {species} ({} {native}) are not directly \
                     comparable: {} and {} are separate authorities and no mapping between them is inferred",
                    a.id_name(),
                    b.id_name(),
                    a.name(),
                    b.name()
                )),
                _ => messages.push(format!(
                    "taxon not compared with ##species {species} (no NCBI Taxonomy ID or ITIS TSN found in one of them)"
                )),
            }
        } else {
            match (taxon_id(uri, false), taxon_id(Some(species), false)) {
                (Some(header), Some(native)) if header != native => messages.push(format!(
                    "taxon {shown} (taxonomy ID {header}) differs from ##species {species} (taxonomy ID {native})"
                )),
                (Some(_), Some(_)) => {}
                _ => messages.push(format!(
                    "taxon not compared with ##species {species} (no NCBI Taxonomy ID found in one of them)"
                )),
            }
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

    /// Review thread #378: the released `record_marker_warnings` stays,
    /// as warnings only.
    #[test]
    #[allow(deprecated)]
    fn the_released_record_marker_warnings_is_kept() {
        let lines = vec![(b";~documentation: a > b".to_vec(), 1u64)];
        let warnings = record_marker_warnings(&lines, b";~");
        assert_eq!(warnings, record_markers(&lines, b";~", None));
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, "R11.record-marker");
    }

    /// P7 review: where a raw marker sits, across lines.
    #[test]
    fn marker_places_by_context() {
        use MarkerPlace::*;
        let run = |lines: &[&str]| -> Vec<Vec<(char, MarkerPlace)>> {
            let mut state = LineState::default();
            lines
                .iter()
                .map(|l| marker_places(l.as_bytes(), &mut state))
                .collect()
        };
        assert_eq!(run(&["a: 'x > y @z'"]), [vec![('>', Value), ('@', Value)]]);
        assert_eq!(run(&["a: x  # ask @b"]), [vec![('@', Comment)]]);
        assert_eq!(run(&["a: 'x#y @z'"]), [vec![('@', Value)]]);
        assert_eq!(run(&["a: \"x # @y\""]), [vec![('@', Value)]]);
        assert_eq!(run(&["a: x#@y"]), [vec![('@', Value)]]);
        for header in ["a: >", "a: >-", "a: >+", "a: >2", "a: >2-", "a: >-  "] {
            assert_eq!(run(&[header]), [vec![('>', Folded)]], "{header}");
        }
        assert_eq!(
            run(&["a: >- # by @b"]),
            [vec![('>', Folded), ('@', Comment)]]
        );
        assert_eq!(
            run(&["- >", "  x @ y"]),
            [vec![('>', Folded)], vec![('@', BlockContent)]]
        );
        // Literal content, then the next key ends the block.
        assert_eq!(
            run(&["a: |", "  x > y", "", "  # @not-a-comment", "b: 'c @ d'"]),
            [
                vec![],
                vec![('>', BlockContent)],
                vec![],
                vec![('@', BlockContent)],
                vec![('@', Value)]
            ]
        );
        // In a sequence of mappings the content is indented beyond the key.
        assert_eq!(
            run(&["- name: |", "    x @ y", "  uri: 'p > q'"]),
            [vec![], vec![('@', BlockContent)], vec![('>', Value)]]
        );
        // A value that only starts with '>' is not a block header.
        assert_eq!(run(&["a: > x"]), [vec![('>', Value)]]);
        // Review 2: ',' starts a scalar only inside a flow collection, so
        // a plain value with a comma and a quote opens no quote.
        assert_eq!(
            run(&["a: Smith, 'Bob > x", "b: y # @z"]),
            [vec![('>', Value)], vec![('@', Comment)]]
        );
        assert_eq!(
            run(&["a: [x, 'y # @z'] # @w"]),
            [vec![('@', Value), ('@', Comment)]]
        );
        assert_eq!(run(&["a: {k: 'v # @z'}"]), [vec![('@', Value)]]);
        // Tags and anchors before a block header.
        for header in ["a: !!str >", "a: &x >", "a: !!str &x >-", "- !!str >"] {
            assert_eq!(
                run(&[header, "    x @ y"]),
                [vec![('>', Folded)], vec![('@', BlockContent)]],
                "{header}"
            );
        }
        assert_eq!(run(&["a: !!str 'x # @y'"]), [vec![('@', Value)]]);
        // A header on its own line: the content belongs to the key.
        assert_eq!(
            run(&["a:", "  >-", "  x @ y", "b: 'c > d'"]),
            [
                vec![],
                vec![('>', Folded)],
                vec![('@', BlockContent)],
                vec![('>', Value)]
            ]
        );
        assert_eq!(
            run(&["-", "  !!str >", "  x @ y"]),
            [vec![], vec![('>', Folded)], vec![('@', BlockContent)]]
        );
        // A plain scalar's continuation line that is only '>' is text.
        assert_eq!(
            run(&["a: some text", "  >", "b: x @ y"]),
            [vec![], vec![('>', Value)], vec![('@', Value)]]
        );
        // At most one chomping and one indentation indicator.
        for (line, place) in [
            ("a: >+-", Value),
            ("a: >22", Value),
            ("a: >-2", Folded),
            ("a: >2+", Folded),
        ] {
            assert_eq!(run(&[line]), [vec![('>', place)]], "{line}");
        }
        // A double-quoted scalar spanning lines: '#' inside it is text.
        assert_eq!(
            run(&["a: \"x", "  # @y\" # @z"]),
            [vec![], vec![('@', Value), ('@', Comment)]]
        );
    }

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
        assert_eq!(itis_tsn(ITIS), Some("180092"));
        assert_eq!(itis_tsn(&format!(" {ITIS}\t")), Some("180092"));
        assert_eq!(itis_tsn(""), None);
        assert_eq!(itis_tsn("abc"), None);
        assert_eq!(itis_tsn(ITIS.trim_end_matches(char::is_numeric)), None);
        assert_eq!(itis_tsn(&ITIS.replace("=180092", "=0180092")), None);
        assert_eq!(itis_tsn(&ITIS.replace("=180092", "=abc")), None);
        assert_eq!(itis_tsn(&format!("{ITIS}&id=9606")), None);
        assert_eq!(itis_tsn(&format!("{ITIS}/")), None);
        assert_eq!(itis_tsn(&ITIS.replace("https:", "http:")), None);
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

    /// The "not compared" warning under the FHGFF3 2.0 contract, where an
    /// ITIS TSN is a recognised identifier too.
    fn not_compared_v1(species: &str) -> Vec<String> {
        vec![format!(
            "taxon not compared with ##species {species} (no NCBI Taxonomy ID or ITIS TSN found in one of them)"
        )]
    }

    fn not_compared_by(species: &str, v1: bool) -> Vec<String> {
        if v1 {
            not_compared_v1(species)
        } else {
            not_compared(species)
        }
    }

    /// (identifier name, authority name) in the mixed-authority warning.
    type Named = (&'static str, &'static str);
    const ITIS_A: Named = ("ITIS TSN", "ITIS");
    const NCBI_A: Named = ("NCBI Taxonomy ID", "NCBI Taxonomy");

    fn not_comparable(
        uri: &str,
        (header_id, header_authority): Named,
        header: &str,
        species: &str,
        (native_id, native_authority): Named,
        native: &str,
    ) -> Vec<String> {
        vec![format!(
            "taxon {uri} ({header_id} {header}) and ##species {species} ({native_id} {native}) are not \
             directly comparable: {header_authority} and {native_authority} are separate authorities \
             and no mapping between them is inferred"
        )]
    }

    /// specs/020 T026: under the FHGFF3 2.0 contract `##species` is compared
    /// by taxid across the forms; otherwise main's behaviour stands. The
    /// ITIS cases are in `species_cross_check_itis` (T026b).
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
        // ITIS next to NCBI: not comparable under the 2.0 contract only.
        assert_eq!(
            species_warnings(&taxon_record(ITIS), ncbi, true),
            not_comparable(ITIS, ITIS_A, "180092", ncbi, NCBI_A, "9606")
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
                    not_compared_by(ncbi, v1),
                    "{uri} {v1}"
                );
            }
        }
        // Under earlier contracts a trailing `&id=` after the ITIS prefix is
        // read as an NCBI taxid, as Python's `_TAXON_ID` reads it; under the
        // 2.0 contract an ITIS-prefixed value is never read as NCBI.
        let with_id = format!("{ITIS}&id=9606");
        assert_eq!(
            species_warnings(&taxon_record(&with_id), ncbi, false),
            Vec::<String>::new()
        );
        assert_eq!(
            species_warnings(&taxon_record(&with_id), mouse, false),
            vec![format!(
                "taxon {with_id} (taxonomy ID 9606) differs from ##species \
                 {mouse} (taxonomy ID 10090)"
            )]
        );
        for species in [ncbi, mouse] {
            assert_eq!(
                species_warnings(&taxon_record(&with_id), species, true),
                not_compared_v1(species)
            );
        }
        // An ITIS value in `##species` next to an NCBI `taxon.uri`.
        assert_eq!(
            species_warnings(&taxon_record(ncbi), ITIS, true),
            not_comparable(ncbi, NCBI_A, "9606", ITIS, ITIS_A, "180092")
        );
        assert_eq!(
            species_warnings(&taxon_record(ncbi), ITIS, false),
            not_compared(ITIS)
        );
    }

    /// specs/020 T026b (Tools#362): under the FHGFF3 2.0 contract two ITIS
    /// TSNs are compared; ITIS next to any NCBI form is not directly
    /// comparable, also when the numbers coincide; no mapping is inferred.
    /// Earlier contracts keep the toolkit's `cross_check` wording.
    #[test]
    fn species_cross_check_itis() {
        let itis = |tsn: &str| format!("{ITIS_TAXON}{tsn}");
        let other = itis("180091");
        let ncbi = "https://identifiers.org/taxonomy:9606";
        let obo = "https://purl.obolibrary.org/obo/NCBITaxon_9606";
        let itis_9606 = itis("9606");
        // Matching TSNs: no warning (surrounding whitespace is trimmed).
        assert!(species_warnings(&taxon_record(ITIS), ITIS, true).is_empty());
        assert!(species_warnings(&taxon_record(ITIS), &format!("{ITIS} "), true).is_empty());
        // Mismatching TSNs: the NCBI mismatch's form.
        assert_eq!(
            species_warnings(&taxon_record(ITIS), &other, true),
            vec![format!(
                "taxon {ITIS} (ITIS TSN 180092) differs from ##species {other} (ITIS TSN 180091)"
            )]
        );
        assert_eq!(
            species_warnings(&taxon_record(&other), ITIS, true),
            vec![format!(
                "taxon {other} (ITIS TSN 180091) differs from ##species {ITIS} (ITIS TSN 180092)"
            )]
        );
        // Mixed authority, in each direction and with every NCBI form.
        for n in [
            ncbi,
            obo,
            "http://purl.obolibrary.org/obo/NCBITaxon_9606",
            "https://www.ncbi.nlm.nih.gov/Taxonomy/Browser/wwwtax.cgi?id=9606",
            "https://www.ncbi.nlm.nih.gov/datasets/taxonomy/9606/",
        ] {
            assert_eq!(
                species_warnings(&taxon_record(ITIS), n, true),
                not_comparable(ITIS, ITIS_A, "180092", n, NCBI_A, "9606"),
                "{n}"
            );
            assert_eq!(
                species_warnings(&taxon_record(n), ITIS, true),
                not_comparable(n, NCBI_A, "9606", ITIS, ITIS_A, "180092"),
                "{n}"
            );
            // Coinciding digits are still not comparable.
            assert_eq!(
                species_warnings(&taxon_record(&itis_9606), n, true),
                not_comparable(&itis_9606, ITIS_A, "9606", n, NCBI_A, "9606"),
                "{n}"
            );
            assert_eq!(
                species_warnings(&taxon_record(n), &itis_9606, true),
                not_comparable(n, NCBI_A, "9606", &itis_9606, ITIS_A, "9606"),
                "{n}"
            );
        }
        // One side has no recognised identifier.
        for (uri, species) in [(ITIS, "abc"), ("abc", ITIS)] {
            assert_eq!(
                species_warnings(&taxon_record(uri), species, true),
                not_compared_v1(species)
            );
        }
        // A near-ITIS value is not ITIS.
        let zero = ITIS.replace("=180092", "=0180092");
        assert_eq!(
            species_warnings(&taxon_record(ITIS), &zero, true),
            not_compared_v1(&zero)
        );
        // Earlier contracts: no ITIS reading, wording unchanged.
        for (uri, species) in [
            (ITIS, ITIS),
            (ITIS, other.as_str()),
            (itis_9606.as_str(), ncbi),
            (ncbi, itis_9606.as_str()),
        ] {
            assert_eq!(
                species_warnings(&taxon_record(uri), species, false),
                not_compared(species),
                "{uri} {species}"
            );
        }
        // An ITIS-prefixed value with a trailing `&id=` is not read as NCBI,
        // on either side: "not compared", never a match.
        let prefixed = format!("{ITIS_TAXON}1&id=9606");
        assert_eq!(v1_taxon(Some(&prefixed)), None);
        assert_eq!(
            v1_taxon(Some(&format!("{ITIS} "))),
            Some((Authority::Itis, "180092".to_owned()))
        );
        assert_eq!(
            species_warnings(&taxon_record(ncbi), &prefixed, true),
            not_compared_v1(&prefixed)
        );
        assert_eq!(
            species_warnings(&taxon_record(&prefixed), ncbi, true),
            not_compared_v1(ncbi)
        );
        // A missing or non-string `taxon.uri` has no identifier. The "not
        // compared" warning shows only `##species`, so the uri's `None` never
        // appears in it.
        for record in [
            r#"{"schemaVersion": "2.0", "taxon": {"name": "x"}}"#,
            r#"{"schemaVersion": "2.0", "taxon": {"name": "x", "uri": 9606}}"#,
            r#"{"schemaVersion": "2.0", "taxon": {"name": "x", "uri": null}}"#,
        ] {
            for species in [ITIS, ncbi] {
                assert_eq!(
                    species_warnings(record, species, true),
                    not_compared_v1(species),
                    "{record} {species}"
                );
            }
        }
        // An NCBI id with a leading zero is still an NCBI form here (the
        // toolkit's `_TAXON_ID` reads the digits as written; the schema, not
        // this comparison, rejects it in `taxon.uri`): next to ITIS it is not
        // comparable, and its digits are shown as written.
        let zero_ncbi = "https://identifiers.org/taxonomy:09606";
        assert_eq!(
            species_warnings(&taxon_record(ITIS), zero_ncbi, true),
            not_comparable(ITIS, ITIS_A, "180092", zero_ncbi, NCBI_A, "09606")
        );
        assert_eq!(
            species_warnings(&taxon_record(zero_ncbi), ITIS, true),
            not_comparable(zero_ncbi, NCBI_A, "09606", ITIS, ITIS_A, "180092")
        );
        // A whitespace-padded ITIS `taxon.uri` is read; the uri is shown as
        // recorded.
        let padded = format!("  {ITIS} ");
        assert!(species_warnings(&taxon_record(&padded), ITIS, true).is_empty());
        assert_eq!(
            species_warnings(&taxon_record(&padded), &other, true),
            vec![format!(
                "taxon {padded} (ITIS TSN 180092) differs from ##species {other} (ITIS TSN 180091)"
            )]
        );
        assert_eq!(
            species_warnings(&taxon_record(&padded), ncbi, true),
            not_comparable(&padded, ITIS_A, "180092", ncbi, NCBI_A, "9606")
        );
        // An `http://` ITIS URL is not the accepted form, on either side.
        let http = ITIS.replace("https:", "http:");
        for (uri, species) in [
            (http.as_str(), ITIS),
            (ITIS, http.as_str()),
            (http.as_str(), ncbi),
            (ncbi, http.as_str()),
        ] {
            assert_eq!(
                species_warnings(&taxon_record(uri), species, true),
                not_compared_v1(species),
                "{uri} {species}"
            );
        }
        // The NCBI comparison is unchanged under the 2.0 contract.
        assert_eq!(
            species_warnings(&taxon_record(ncbi), obo, true),
            Vec::<String>::new()
        );
        assert_eq!(
            species_warnings(
                &taxon_record(ncbi),
                "https://identifiers.org/taxonomy:10090",
                true
            ),
            vec![format!(
                "taxon {ncbi} (taxonomy ID 9606) differs from ##species \
                 https://identifiers.org/taxonomy:10090 (taxonomy ID 10090)"
            )]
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
