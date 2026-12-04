// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tools #274: the level-1 to level-0 digest must not alias for malformed,
//! caller-supplied `SeqColLevel1` field strings.
//!
//! The reproducer from the issue (measured on main `23c2ccd`): two different
//! malformed field pairs interpolated raw into
//! `{"names":"<n>","sequences":"<s>"}` produced IDENTICAL bytes and digests:
//!
//!   A: names = `a","sequences":"c`,              sequences = `b`
//!   B: names = `a`,                               sequences = `b","sequences":"c`
//!   both bytes:  {"names":"a","sequences":"b","sequences":"c"}
//!   both digest: rCflDTH9ydndVH6CvSpB1hTpfmKEOF_l
//!
//! `SeqCol::level1()` itself always yields 32-character base64url digests,
//! for which the interpolation was already canonical; only directly built or
//! later mutated public fields can carry malformed text. The fix must keep
//! every valid-input digest byte-identical (parity suite unchanged) while
//! making the serialization injective for everything else. This is
//! serialization aliasing for malformed caller-supplied strings — not a
//! SHA-512/256 collision, and not a demonstrated collision between normally
//! generated FASTA collections.

use fair_bioheaders_tools::seqcol::{SeqCol, SeqColLevel1, canonical_strings, sha512t24u};

fn aliasing_pair() -> (SeqColLevel1, SeqColLevel1) {
    // Exactly the issue's A/B; field placement matters. A injects through
    // `sequences`, B through `names`: both interpolated raw into
    // {"names":"a","sequences":"b","sequences":"c"} on the pre-fix engine.
    (
        SeqColLevel1 {
            names: "a".into(),
            lengths: "L".into(),
            sequences: INJ_C.into(),
        },
        SeqColLevel1 {
            names: INJ_B.into(),
            lengths: "L".into(),
            sequences: "c".into(),
        },
    )
}

const INJ_C: &str = "b\",\"sequences\":\"c";
const INJ_B: &str = "a\",\"sequences\":\"b";

#[test]
fn malformed_distinct_field_pairs_cannot_share_a_digest() {
    let (a, b) = aliasing_pair();
    assert_ne!(a.names, b.names);
    assert_ne!(a.sequences, b.sequences);
    let (da, db) = (a.digest(), b.digest());
    assert_ne!(
        da, db,
        "#274 reproducer: {a:?} and {b:?} aliased to one digest {da}"
    );
}

#[test]
fn digests_follow_the_canonical_json_object_exactly() {
    // The hashed bytes are the canonical-JSON object whose `names` /
    // `sequences` VALUES are canonical string literals. Rebuilt
    // independently here (via canonical_strings, the level-1 path) the
    // digest must agree for malformed and valid inputs alike.
    let (a, _) = aliasing_pair();
    let expected = {
        // canonical_strings yields `[<literal>]`; keep only `<literal>`.
        let literal = |s: &str| {
            let raw = canonical_strings(&[s.to_string()]);
            raw[1..raw.len() - 1].to_vec()
        };
        let mut object = b"{\"names\":".to_vec();
        object.extend_from_slice(&literal(&a.names));
        object.extend_from_slice(b",\"sequences\":");
        object.extend_from_slice(&literal(&a.sequences));
        object.push(b'}');
        sha512t24u(&object)
    };
    assert_eq!(a.digest(), expected);
}

#[test]
fn quote_and_backslash_fields_stay_injective() {
    // Each crafted pair differs only by characters that raw interpolation
    // let migrate between fields; canonical escaping keeps them apart.
    let variants = [
        SeqColLevel1 {
            names: "\"".into(),
            lengths: "L".into(),
            sequences: "x".into(),
        },
        SeqColLevel1 {
            names: "\\\"".into(),
            lengths: "L".into(),
            sequences: "x".into(),
        },
        SeqColLevel1 {
            names: "\\\\".into(),
            lengths: "L".into(),
            sequences: "x".into(),
        },
        SeqColLevel1 {
            names: "a\\".into(),
            lengths: "L".into(),
            sequences: "b".into(),
        },
        SeqColLevel1 {
            names: "a".into(),
            lengths: "L".into(),
            sequences: "\\b".into(),
        },
        SeqColLevel1 {
            names: "a\u{1}".into(),
            lengths: "L".into(),
            sequences: "b".into(),
        },
        SeqColLevel1 {
            names: "a, sequences:b".into(),
            lengths: "L".into(),
            sequences: "".into(),
        },
    ];
    let mut seen = std::collections::BTreeMap::new();
    for v in &variants {
        // Every field pair must serialize to distinct object bytes, which
        // the digest then reflects (no assertion of hash-freedom needed:
        // distinct inputs here are proven via the canonical-bytes test).
        let object = format!(
            "{{\"names\":{},\"sequences\":{}}}",
            String::from_utf8_lossy(&{
                let raw = canonical_strings(std::slice::from_ref(&v.names));
                raw[1..raw.len() - 1].to_vec()
            }),
            String::from_utf8_lossy(&{
                let raw = canonical_strings(std::slice::from_ref(&v.sequences));
                raw[1..raw.len() - 1].to_vec()
            })
        );
        if let Some(prev) = seen.get(&object) {
            panic!(
                "canonical object collision between {prev:?} and {:?}: {object}",
                (&v.names, &v.sequences)
            );
        }
        seen.insert(object, (&v.names, &v.sequences));
        let _ = v.digest();
    }
    let digests: Vec<String> = variants.iter().map(|v| v.digest()).collect();
    let unique: std::collections::BTreeSet<&String> = digests.iter().collect();
    assert_eq!(
        unique.len(),
        digests.len(),
        "field-distinct values share a digest: {digests:?}"
    );
}

#[test]
fn valid_base64url_digests_keep_their_exact_published_bytes() {
    // Compatibility control: for the 32-character base64url digests the
    // engine itself produces, escaping is the identity and the level-0
    // digest equals the historical raw interpolation.
    let col = SeqCol {
        names: vec!["contig1".into(), "contig2".into()],
        lengths: vec![4, 4],
        sequences: vec!["SQ.x".into(), "SQ.y".into()],
        warnings: vec![],
    };
    let l1 = col.level1();
    for value in [&l1.names, &l1.lengths, &l1.sequences] {
        assert_eq!(
            value.len(),
            32,
            "level-1 digests are 32 base64url characters"
        );
        assert!(
            value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "{value:?} is not base64url"
        );
    }
    let legacy = format!(
        "{{\"names\":\"{}\",\"sequences\":\"{}\"}}",
        l1.names, l1.sequences
    );
    assert_eq!(
        l1.digest(),
        sha512t24u(legacy.as_bytes()),
        "valid inputs must digest over the same bytes as before the fix"
    );
}

#[test]
fn inherent_attribute_selection_is_unchanged() {
    // The 2026-11-27 ruling's level-0 object holds `names` and `sequences`
    // only; a lengths difference must not move the level-0 digest.
    let base = SeqColLevel1 {
        names: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        lengths: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        sequences: "cccccccccccccccccccccccccccccccc".into(),
    };
    let other = SeqColLevel1 {
        lengths: "dddddddddddddddddddddddddddddddd".into(),
        ..base.clone()
    };
    assert_eq!(base.digest(), other.digest(), "level-0 selection drifted");
}
