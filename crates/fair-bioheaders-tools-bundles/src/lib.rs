// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Digest-pinned FAIR-bioHeaders contract bytes, the V1-V7 selection table and
//! consumer support profiles, compiled into the engine (Tools#213).
//!
//! Schema bytes are byte copies of the specification's released (and one
//! historical draft) contracts, plus the contracts of a release the
//! specification prepares before its tag (`prepared` in the manifest,
//! specs/020), which no consumer profile but a test profile lists.
//! `data/bundle.json` records each file's source and SHA-256, which the core
//! crate's tests verify (`tests/bundle_integrity.rs`). This crate has no
//! logic.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// The bundle manifest (`data/bundle.json`).
pub const BUNDLE_JSON: &str = include_str!("../data/bundle.json");

/// Every bundled schema file, by file name.
pub const SCHEMAS: &[(&str, &[u8])] = &[
    (
        "fhgff3-1.0.json",
        include_bytes!("../data/schemas/fhgff3-1.0.json"),
    ),
    (
        "fhgff3-1.1.json",
        include_bytes!("../data/schemas/fhgff3-1.1.json"),
    ),
    (
        "fhgff3-1.2.json",
        include_bytes!("../data/schemas/fhgff3-1.2.json"),
    ),
    (
        "fhgff3-2.0.json",
        include_bytes!("../data/schemas/fhgff3-2.0.json"),
    ),
    (
        "fhp-1.0.json",
        include_bytes!("../data/schemas/fhp-1.0.json"),
    ),
    (
        "fhp-1.1.json",
        include_bytes!("../data/schemas/fhp-1.1.json"),
    ),
    (
        "fhp-1.2.json",
        include_bytes!("../data/schemas/fhp-1.2.json"),
    ),
    (
        "fhp-2.0.json",
        include_bytes!("../data/schemas/fhp-2.0.json"),
    ),
    ("fhr-1.json", include_bytes!("../data/schemas/fhr-1.json")),
    (
        "fhr-2.0.json",
        include_bytes!("../data/schemas/fhr-2.0.json"),
    ),
    (
        "fhr-2.1.json",
        include_bytes!("../data/schemas/fhr-2.1.json"),
    ),
    (
        "fhr-3.0.json",
        include_bytes!("../data/schemas/fhr-3.0.json"),
    ),
    (
        "fht-1.0.json",
        include_bytes!("../data/schemas/fht-1.0.json"),
    ),
    (
        "fht-draft.json",
        include_bytes!("../data/schemas/fht-draft.json"),
    ),
];

/// Consumer support profiles: `(id, definition JSON)`. `family-1` is the
/// engine's default (specs/020); `python` and `test-narrow` keep their bytes.
pub const PROFILES: &[(&str, &str)] = &[
    ("family-1", include_str!("../data/profiles/family-1.json")),
    ("python", include_str!("../data/profiles/python.json")),
    (
        "test-narrow",
        include_str!("../data/profiles/test-narrow.json"),
    ),
];

/// The FHGM model-contract registry (`data/fhgm/registry.json`): the
/// `modelContracts.FHGM` (published native 0.1) and `drafts.FHGM` (historical
/// owning V7 snapshot) rows of the toolkit's `bioheaders/schemas/bundled.json`,
/// verbatim. Kept apart from [`BUNDLE_JSON`]: FHGM is a native model carried by
/// FHGFF3, not a header schema, and never takes part in header selection.
pub const FHGM_REGISTRY: &str = include_str!("../data/fhgm/registry.json");

/// The FHGM contract bytes the registry rows name, by their `file` value.
pub const FHGM_FILES: &[(&str, &[u8])] = &[
    (
        "schemas/fhgm-model-0.1.json",
        include_bytes!("../data/fhgm/fhgm-model-0.1.json"),
    ),
    (
        "schemas/fhgm-model-draft.json",
        include_bytes!("../data/fhgm/fhgm-model-draft.json"),
    ),
    (
        "schemas/fhgm-transport-draft.json",
        include_bytes!("../data/fhgm/fhgm-transport-draft.json"),
    ),
];

/// The bytes of the FHGM contract file `name` (a registry row's `file`).
pub fn fhgm_file(name: &str) -> Option<&'static [u8]> {
    FHGM_FILES.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// The bytes of the bundled schema `name`.
pub fn schema(name: &str) -> Option<&'static [u8]> {
    SCHEMAS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

/// The definition of profile `id`.
pub fn profile(id: &str) -> Option<&'static str> {
    PROFILES.iter().find(|(n, _)| *n == id).map(|(_, b)| *b)
}
