// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The non-blank character class of the v1.0.0 contracts (specs/020 P3,
//! FR-013, research R-03).
//!
//! FHR 3.0, FHP 2.0 and FHGFF3 2.0 require text values, list items, author,
//! software and source names, `taxon.name` and the part of an `identifier`
//! after its prefix to hold at least one character outside the class
//!
//! ```text
//! [\t-\r \x1c-\x1f\x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]
//! ```
//!
//! The JSON Schema `pattern` keywords check that; the engine never
//! re-implements them. Any native code that needs to know whether a value is
//! blank uses [`is_schema_space`] and [`is_blank`], never `str::trim` or
//! `char::is_whitespace`: Rust's `White_Space` treats U+001C to U+001F and
//! U+FEFF as text, the class treats them as space. U+200B (zero width space)
//! is text in both. Leading and trailing space is data, never trimmed.

/// Whether `c` is in the contracts' non-blank class, i.e. counts as space.
pub fn is_schema_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{1c}'..='\u{1f}'
            | '\u{85}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// Whether `text` is blank under the contracts: empty, or only
/// [`is_schema_space`] characters.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(is_schema_space)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The class exactly as the bundled v1.0.0 bytes write it.
    const CLASS: &str =
        r"[^\t-\r \x1c-\x1f\x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]";

    /// Every pattern in the v1.0.0 schemas that embeds the class, so a
    /// later contract that edits it fails here rather than drifting.
    fn class_patterns() -> Vec<String> {
        fn walk(node: &serde_json::Value, out: &mut Vec<String>) {
            match node {
                serde_json::Value::Object(map) => {
                    if let Some(serde_json::Value::String(p)) = map.get("pattern") {
                        out.push(p.clone());
                    }
                    map.values().for_each(|v| walk(v, out));
                }
                serde_json::Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for file in ["fhr-3.0.json", "fhp-2.0.json", "fhgff3-2.0.json"] {
            let bytes = fair_bioheaders_tools_bundles::schema(file).expect(file);
            walk(&serde_json::from_slice(bytes).unwrap(), &mut out);
        }
        out
    }

    /// Exact counts at the pinned v1.0.0 bytes: 27 plain non-blank
    /// patterns and 12 anchored ones that embed the class (5 DOI suffixes,
    /// 5 identifier suffixes, 2 whole-token values), each with the class
    /// text unchanged. A contract edit changes a count and fails here.
    #[test]
    fn the_contracts_use_this_class() {
        let patterns = class_patterns();
        let plain = patterns.iter().filter(|p| p.as_str() == CLASS).count();
        assert_eq!(plain, 27);
        let body = &CLASS[2..CLASS.len() - 1];
        let embedding: Vec<&String> = patterns
            .iter()
            .filter(|p| p.as_str() != CLASS && p.contains(body))
            .collect();
        assert_eq!(embedding.len(), 12, "{embedding:#?}");
        // No pattern carries a variant of the class (a changed range).
        for p in &patterns {
            if p.contains(r"\ufeff") || p.contains(r"\x1c") || p.contains(r"\u3000") {
                assert!(p.contains(body), "{p}");
            }
        }
    }

    /// FR-013: the predicate equals the compiled schema pattern (regress,
    /// `u`, as the validator runs it) on every scalar value.
    #[test]
    fn equals_the_compiled_pattern_on_every_code_point() {
        let regex = regress::Regex::with_flags(CLASS, "u").unwrap();
        let mut buf = [0u8; 4];
        for c in (0..=0x10_ffff_u32).filter_map(char::from_u32) {
            let text: &str = c.encode_utf8(&mut buf);
            assert_eq!(
                regex.find(text).is_none(),
                is_schema_space(c),
                "U+{:04X}",
                c as u32
            );
        }
    }

    /// The documented difference from Rust's `White_Space`: exactly
    /// U+001C to U+001F and U+FEFF.
    #[test]
    fn differs_from_char_is_whitespace_only_on_1c_1f_and_feff() {
        let differ: Vec<u32> = (0..=0x10_ffff_u32)
            .filter_map(char::from_u32)
            .filter(|&c| c.is_whitespace() != is_schema_space(c))
            .map(|c| c as u32)
            .collect();
        assert_eq!(differ, vec![0x1c, 0x1d, 0x1e, 0x1f, 0xfeff]);
    }

    #[test]
    fn blank_edges() {
        for blank in [
            "",
            " ",
            "\t",
            "\u{3000}",
            "\u{feff}",
            "\u{a0}",
            "\u{85}",
            "\u{1f} \r\n",
        ] {
            assert!(is_blank(blank), "{blank:?}");
        }
        // U+200B is text; leading and trailing space is data.
        for text in ["\u{200b}", " a ", "a", "\u{200e}", "\u{180e}"] {
            assert!(!is_blank(text), "{text:?}");
        }
    }
}
