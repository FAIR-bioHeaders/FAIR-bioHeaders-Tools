// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Record-aware schema selection (SCHEMA-VERSIONS.md V1–V8) over the bundled
//! contracts, filtered by the engine's consumer support profile.
//!
//! Port of `bioheaders/selection.py` (toolkit 0.13.1). Schemas are never
//! fetched; an unknown release is unsupported (V4) with no fallback. The FHT
//! draft lane is opened only by an explicit builder option, never by the
//! environment.

use crate::value::Value;
use crate::yaml::py_repr;
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const RAW_PREFIX: &str = "https://raw.githubusercontent.com/FAIR-bioHeaders/";
const W3ID_PREFIX: &str = "https://w3id.org/fair-bioheaders/";
const FHT_DRAFT_RAW: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FHT-Specification/main/fht.json";
const FHR1_RELEASE: &str = "v0.3.1";
const DRAFT_ENV: &str = "BIOHEADERS_EXPERIMENTAL_FHT";

/// The parsed contract bundle.
#[derive(Debug, Clone)]
pub struct Bundle {
    /// Release tag → header type → file name.
    pub releases: BTreeMap<String, BTreeMap<String, String>>,
    /// The FHT draft file, citation, revision and digest.
    pub fht_draft: Option<(String, String, String)>,
    /// File name → SHA-256.
    pub digests: BTreeMap<String, String>,
    /// SHA-256 of `bundle.json`.
    pub manifest_sha256: String,
    /// `fhb-` + 16 hex digits of the manifest digest.
    pub bundle_id: String,
    /// The specification commit of the current release.
    pub spec_commit: String,
    /// Prepared releases (contracts from an untagged specification commit,
    /// specs/020): release tag → that commit. Selected only by a profile
    /// that lists them; otherwise read as unknown (V4), as before they were
    /// bundled.
    pub prepared: BTreeMap<String, String>,
    /// File name → (header type, contract version), from the
    /// specification's `schemas/versions.json`.
    pub contracts: BTreeMap<String, (String, String)>,
}

impl Bundle {
    /// Parse the compiled-in bundle.
    pub fn load() -> Bundle {
        let text = fair_bioheaders_tools_bundles::BUNDLE_JSON;
        let json: Json = serde_json::from_str(text).expect("bundle.json is valid JSON");
        let mut releases = BTreeMap::new();
        for (tag, row) in json["releases"].as_object().expect("releases") {
            let mut types = BTreeMap::new();
            for (kind, file) in row.as_object().expect("release row") {
                types.insert(kind.clone(), file.as_str().expect("file").to_owned());
            }
            releases.insert(tag.clone(), types);
        }
        let fht_draft = json["drafts"].get("FHT").map(|d| {
            (
                d["file"].as_str().unwrap_or_default().to_owned(),
                d["revision"].as_str().unwrap_or_default().to_owned(),
                d["sha256"].as_str().unwrap_or_default().to_owned(),
            )
        });
        let mut digests = BTreeMap::new();
        for (name, entry) in json["files"].as_object().expect("files") {
            digests.insert(
                name.clone(),
                entry["sha256"].as_str().unwrap_or_default().to_owned(),
            );
        }
        let mut prepared = BTreeMap::new();
        if let Some(rows) = json.get("prepared").and_then(Json::as_object) {
            for (tag, row) in rows {
                let commit = row["commit"].as_str().unwrap_or_default().to_owned();
                prepared.insert(tag.clone(), commit);
            }
        }
        let mut contracts = BTreeMap::new();
        if let Some(rows) = json.get("contracts").and_then(Json::as_object) {
            for (name, row) in rows {
                let kind = row["type"].as_str().unwrap_or_default().to_owned();
                let version = row["version"].as_str().unwrap_or_default().to_owned();
                contracts.insert(name.clone(), (kind, version));
            }
        }
        let manifest_sha256 = hex(&Sha256::digest(text.as_bytes()));
        Bundle {
            releases,
            fht_draft,
            digests,
            bundle_id: format!("fhb-{}", &manifest_sha256[..16]),
            manifest_sha256,
            spec_commit: json["specCommit"].as_str().unwrap_or_default().to_owned(),
            prepared,
            contracts,
        }
    }
}

/// A consumer support profile.
#[derive(Debug, Clone)]
pub struct Profile {
    /// Profile id.
    pub id: String,
    /// The release that raw-main citations select for this consumer.
    pub current_release: String,
    /// Releases this consumer supports.
    pub releases: Vec<String>,
    /// Draft lanes this consumer may enable.
    pub draft_lanes: Vec<String>,
    /// Consumer exact-integer bound for FHT C1, if any.
    pub consumer_exact_integer_bits: Option<u32>,
    /// SHA-256 of the definition.
    pub sha256: String,
}

impl Profile {
    /// The compiled-in profile `id`.
    pub fn load(id: &str) -> Option<Profile> {
        let text = fair_bioheaders_tools_bundles::profile(id)?;
        let json: Json = serde_json::from_str(text).ok()?;
        let list = |key: &str| -> Vec<String> {
            json[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        Some(Profile {
            id: json["id"].as_str()?.to_owned(),
            current_release: json["currentRelease"].as_str()?.to_owned(),
            releases: list("releases"),
            draft_lanes: list("draftLanes"),
            consumer_exact_integer_bits: json["consumerExactIntegerBits"]
                .as_u64()
                .map(|v| v as u32),
            sha256: hex(&Sha256::digest(text.as_bytes())),
        })
    }
}

/// The bundled schema files an engine with `profile` can select: those of
/// the profile's releases and current release, and the draft files of the
/// draft lanes it may open, plus every FHGFF3 base the FHGM registry names
/// (the FHGM lane takes its base from the registry, not the selector, so a
/// profile without those releases still needs them compiled). Its schemas
/// are compiled at engine build (`Schemas::compile_files`); a file outside
/// this set is never selected.
pub fn profile_files(bundle: &Bundle, profile: &Profile) -> std::collections::BTreeSet<String> {
    let mut files = std::collections::BTreeSet::new();
    let releases = profile
        .releases
        .iter()
        .chain(std::iter::once(&profile.current_release));
    for release in releases {
        if let Some(row) = bundle.releases.get(release) {
            files.extend(row.values().cloned());
        }
    }
    if profile.draft_lanes.iter().any(|lane| lane == "fht") {
        if let Some((file, _, _)) = &bundle.fht_draft {
            files.insert(file.clone());
        }
    }
    files.extend(fhgm_base_files());
    files
}

/// The FHGFF3 base files (names without `schemas/`) that the bundled FHGM
/// registry's native contract and draft name.
pub fn fhgm_base_files() -> std::collections::BTreeSet<String> {
    let json: Json = serde_json::from_str(fair_bioheaders_tools_bundles::FHGM_REGISTRY)
        .expect("the bundled FHGM registry is valid JSON");
    ["modelContracts", "drafts"]
        .iter()
        .filter_map(|table| json[table]["FHGM"]["bases"].as_array())
        .flatten()
        .filter_map(|row| row["file"].as_str())
        .map(|file| file.strip_prefix("schemas/").unwrap_or(file).to_owned())
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a `schema` value selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// A bundled file.
    Selected {
        header_type: String,
        release: String,
        file: String,
        rule: &'static str,
        draft: bool,
    },
    /// V4: not available.
    Unsupported {
        header_type: String,
        message: String,
    },
    /// Bundled, but outside this consumer's profile.
    OutsideProfile {
        header_type: String,
        release: String,
        message: String,
    },
}

/// The selection context: bundle, profile and enabled lanes.
#[derive(Debug, Clone)]
pub struct Selector {
    bundle: Bundle,
    profile: Profile,
    fht_draft_lane: bool,
}

impl Selector {
    /// A selector; `fht_draft_lane` opens the historical FHT draft (V7).
    pub fn new(bundle: Bundle, profile: Profile, fht_draft_lane: bool) -> Selector {
        Selector {
            bundle,
            profile,
            fht_draft_lane,
        }
    }

    /// The bundle.
    pub fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    /// The profile.
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    fn current_files(&self) -> &BTreeMap<String, String> {
        self.bundle
            .releases
            .get(&self.profile.current_release)
            .expect("profile current release is bundled")
    }

    fn profile_has(&self, release: &str, kind: &str) -> bool {
        self.profile.releases.iter().any(|r| r == release)
            && self
                .bundle
                .releases
                .get(release)
                .is_some_and(|row| row.contains_key(kind))
    }

    /// Whether FHT is selectable at all (a released FHT within the profile).
    pub fn shared_fht_available(&self) -> bool {
        self.profile.releases.iter().any(|r| {
            self.bundle
                .releases
                .get(r)
                .is_some_and(|row| row.contains_key("FHT"))
        })
    }

    /// `(header type, ref)` for a FAIR-bioHeaders schema URL, else `None`.
    pub fn parse(&self, value: &str) -> Option<(String, String, bool)> {
        if let Some((kind, reference)) = parse_raw(
            value,
            &["FHR-Specification", "FAIR-bioHeaders-Specification"],
            &["fhr", "fhp", "fhgff3"],
        ) {
            return Some((type_name(&kind), reference, false));
        }
        if let Some((kind, release)) = parse_w3id(value, &["fhr", "fhp", "fhgff3"]) {
            return Some((type_name(&kind), release, true));
        }
        if self.shared_fht_available() {
            if let Some((_, reference)) =
                parse_raw(value, &["FAIR-bioHeaders-Specification"], &["fht"])
            {
                return Some(("FHT".into(), reference, false));
            }
            if let Some((_, release)) = parse_w3id(value, &["fht"]) {
                return Some(("FHT".into(), release, true));
            }
        }
        if self.fht_draft_lane && value == FHT_DRAFT_RAW {
            return Some(("FHT".into(), "main".into(), false));
        }
        None
    }

    /// The header type a `schema` value names (V5: FHR otherwise).
    pub fn header_type(&self, schema: Option<&Value>) -> String {
        schema
            .and_then(Value::as_str)
            .and_then(|s| self.parse(s))
            .map_or_else(|| "FHR".to_owned(), |p| p.0)
    }

    /// The header type of a record.
    pub fn record_header_type(&self, record: &Value) -> String {
        self.header_type(record.get("schema"))
    }

    fn supported(&self, kind: &str) -> Vec<String> {
        let mut names = Vec::new();
        if self.current_files().contains_key(kind) {
            names.push(format!("main ({})", self.profile.current_release));
        }
        for release in &self.profile.releases {
            if self
                .bundle
                .releases
                .get(release)
                .is_some_and(|row| row.contains_key(kind))
            {
                names.push(release.clone());
            }
        }
        names
    }

    fn unsupported(&self, value: &str, kind: &str) -> Choice {
        Choice::Unsupported {
            header_type: kind.to_owned(),
            message: format!(
                "unsupported schema version: {} (this tool has {kind} schemas for {})",
                py_repr(value),
                self.supported(kind).join(", ")
            ),
        }
    }

    /// Select for a `schema` value alone (V1–V5, V7; the record rules V6
    /// and V8 need the `schemaVersion`: [`Selector::select_record`]).
    pub fn select(&self, schema: Option<&str>) -> Choice {
        let Some(value) = schema else {
            return self.current("FHR", "V5");
        };
        let Some((kind, reference, w3id)) = self.parse(value) else {
            return self.current("FHR", "V5");
        };
        if kind == "FHT" && value == FHT_DRAFT_RAW {
            let (file, _, _) = self.bundle.fht_draft.clone().unwrap_or_default();
            return Choice::Selected {
                header_type: kind,
                release: "main".into(),
                file,
                rule: "V7",
                draft: true,
            };
        }
        if reference == "main" && self.current_files().contains_key(&kind) {
            return self.current(&kind, "V1");
        }
        if is_release(&reference) {
            if self.profile_has(&reference, &kind) {
                let file = self.bundle.releases[&reference][&kind].clone();
                return Choice::Selected {
                    header_type: kind,
                    release: reference,
                    file,
                    rule: if w3id { "V3" } else { "V2" },
                    draft: false,
                };
            }
            // A prepared release outside the profile is not reported as
            // bundled: the reader answers V4, exactly as before the bytes
            // were added (specs/020 FR-002).
            if !self.bundle.prepared.contains_key(&reference)
                && self
                    .bundle
                    .releases
                    .get(&reference)
                    .is_some_and(|row| row.contains_key(&kind))
            {
                return Choice::OutsideProfile {
                    header_type: kind.clone(),
                    release: reference.clone(),
                    message: format!(
                        "unsupported schema version: {} is outside the {} support profile (this tool has {kind} schemas for {})",
                        py_repr(value),
                        self.profile.id,
                        self.supported(&kind).join(", ")
                    ),
                };
            }
        }
        self.unsupported(value, &kind)
    }

    fn current(&self, kind: &str, rule: &'static str) -> Choice {
        match self.current_files().get(kind) {
            Some(file) => Choice::Selected {
                header_type: kind.to_owned(),
                release: self.profile.current_release.clone(),
                file: file.clone(),
                rule,
                draft: false,
            },
            None => self.unsupported(kind, kind),
        }
    }

    /// Select for a record (V1–V8: V6 and V8 before V1/V5).
    pub fn select_record(&self, record: &Value) -> Choice {
        self.select_record_with(record, self.earlier_major(record).as_ref())
    }

    /// The record's selection warnings and its choice, with V8 evaluated
    /// once ([`Selector::warnings`] then [`Selector::select_record`]).
    pub fn select_record_and_warn(&self, record: &Value) -> (Vec<(&'static str, String)>, Choice) {
        let earlier = self.earlier_major(record);
        (
            self.warnings_with(record, earlier.as_ref()),
            self.select_record_with(record, earlier.as_ref()),
        )
    }

    fn select_record_with(&self, record: &Value, earlier: Option<&EarlierMajor>) -> Choice {
        if self.reads_as_fhr1(record) {
            if self.profile_has(FHR1_RELEASE, "FHR") {
                return Choice::Selected {
                    header_type: "FHR".into(),
                    release: FHR1_RELEASE.into(),
                    file: self.bundle.releases[FHR1_RELEASE]["FHR"].clone(),
                    rule: "V6",
                    draft: false,
                };
            }
            return Choice::OutsideProfile {
                header_type: "FHR".into(),
                release: FHR1_RELEASE.into(),
                message: format!(
                    "unsupported schema version: FHR 1 ({FHR1_RELEASE}) is outside the {} support profile",
                    self.profile.id
                ),
            };
        }
        if let Some(earlier) = earlier {
            return Choice::Selected {
                header_type: earlier.header_type.clone(),
                release: earlier.release.clone(),
                file: earlier.file.clone(),
                rule: "V8",
                draft: false,
            };
        }
        let schema = record.get("schema");
        match schema {
            Some(Value::String(s)) => self.select(Some(s)),
            _ => self.select(None),
        }
    }

    /// V6: raw-main `fhr.json` with `schemaVersion` the number 1.
    pub fn reads_as_fhr1(&self, record: &Value) -> bool {
        let Some(Value::String(schema)) = record.get("schema") else {
            return false;
        };
        let parsed = self.parse(schema);
        if parsed.as_ref().map(|(k, r, _)| (k.as_str(), r.as_str())) != Some(("FHR", "main")) {
            return false;
        }
        matches!(record.get("schemaVersion"), Some(Value::Number(n)) if n.is_integral() && n.canonical() == "1")
    }

    /// V8: a record whose `schema` is the raw-main URL of FHR, FHP or
    /// FHGFF3 (either repository name), or a string V5 reads as FHR, and
    /// whose `schemaVersion` is a string `"M.N"` with M below the major of
    /// the profile's current contract of that type, reads against the
    /// highest profile release (prepared releases skipped) whose contract of
    /// that type is `M.K` with K ≥ N. `None` when V8 does not apply: V1 or
    /// V5 then apply unchanged.
    pub fn earlier_major(&self, record: &Value) -> Option<EarlierMajor> {
        let Some(Value::String(schema)) = record.get("schema") else {
            return None;
        };
        let (header_type, raw_main) = match self.parse(schema) {
            Some((kind, reference, false))
                if reference == "main" && matches!(kind.as_str(), "FHR" | "FHP" | "FHGFF3") =>
            {
                (kind, true)
            }
            Some(_) => return None,
            None => ("FHR".to_owned(), false),
        };
        let Some(Value::String(stated)) = record.get("schemaVersion") else {
            return None;
        };
        let (major, minor) = major_minor(stated)?;
        let current = self.current_version(&header_type)?;
        if major >= major_minor(current)?.0 {
            return None;
        }
        let (release, file, contract) = self
            .profile
            .releases
            .iter()
            .filter(|release| !self.bundle.prepared.contains_key(*release))
            .filter_map(|release| {
                let file = self.bundle.releases.get(release)?.get(&header_type)?;
                let (_, version) = self.bundle.contracts.get(file)?;
                let (m, k) = major_minor(version)?;
                (m == major && k >= minor).then_some((release, file, version))
            })
            .max_by_key(|(release, _, _)| release_key(release))?;
        Some(EarlierMajor {
            header_type,
            stated: stated.clone(),
            schema: (!raw_main).then(|| schema.clone()),
            release: release.clone(),
            file: file.clone(),
            contract: contract.clone(),
            current: current.to_owned(),
        })
    }

    /// R11 (FORMAT.md; specs/020 R-06): whether a raw `>` or `@` on a FASTA
    /// header line of `record` is an error rather than a warning. It is when
    /// `header_type`, the type selection (V1–V8) reports, is FHR and the
    /// stated `schemaVersion` is at least `"3.0"`, or FHP and at least
    /// `"2.0"`. The stated version is read only as a string `"M.N"` (each
    /// part `0` or without a leading zero) and compared as numbers of any
    /// size, so `"3.10"`, `"10.0"` and `"99999999999999999999.0"` count; a
    /// number, `"3"`, `"03.0"` or a missing value never makes it an error.
    /// The rule is keyed to the stated version, not to the selected
    /// contract. A profile whose current contract of that type predates the
    /// rule (`python`, `test-narrow`) reads as the toolkit it mirrors:
    /// always the warning.
    pub fn raw_marker_is_error(&self, header_type: &str, record: &Value) -> bool {
        let threshold = match header_type {
            "FHR" => ("3", "0"),
            "FHP" => ("2", "0"),
            _ => return false,
        };
        let implements = self
            .current_version(header_type)
            .is_some_and(|current| version_at_least(current, threshold));
        if !implements {
            return false;
        }
        let Some(Value::String(stated)) = record.get("schemaVersion") else {
            return false;
        };
        version_at_least(stated, threshold)
    }

    /// The contract version of the profile's current file of `kind`, from
    /// the bundle's `contracts` table.
    fn current_version(&self, kind: &str) -> Option<&str> {
        let file = self.current_files().get(kind)?;
        self.bundle.contracts.get(file).map(|(_, v)| v.as_str())
    }

    /// Selection warnings (V6, V8, V7, V5 near-miss), in the Python order
    /// (V8 has no Python reading yet; it sits beside V6, which it excludes).
    pub fn warnings(&self, record: &Value) -> Vec<(&'static str, String)> {
        self.warnings_with(record, self.earlier_major(record).as_ref())
    }

    fn warnings_with(
        &self,
        record: &Value,
        earlier: Option<&EarlierMajor>,
    ) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        if self.reads_as_fhr1(record) {
            out.push(("V6", self.fhr1_warning()));
        }
        if let Some(earlier) = earlier {
            out.push(("V8", earlier.warning()));
        }
        let schema = record.get("schema").and_then(Value::as_str);
        if let Some(value) = schema {
            if self.fht_draft_lane && value == FHT_DRAFT_RAW {
                let (_, revision, digest) = self.bundle.fht_draft.clone().unwrap_or_default();
                out.push((
                    "V7",
                    format!(
                        "schema {value} selects the bundled FHT draft contract (commit {revision}, sha256 {digest} of those bytes) \
                         (development only, not a released schema; experimental opt-in via {DRAFT_ENV}, see docs/FHT-SELECTION-DESIGN.md)"
                    ),
                ));
            }
            // A V8 reading names the release it reads, so the near-miss
            // says nothing about "the current schema" or "did you mean
            // …/v1.0.0" (review L1); a type-mismatch note ("read as FHR,
            // not FHP") still applies and is kept (review round 2, L-A).
            if let Some(message) = self.near_miss_warning(value, earlier.is_some()) {
                out.push(("V5", message));
            }
        }
        out
    }

    fn fhr1_warning(&self) -> String {
        let current = self.current_fhr_version();
        format!(
            "schemaVersion 1 via the raw-main schema URL is read as FHR 1 ({FHR1_RELEASE}); \
             cite {W3ID_PREFIX}fhr/{FHR1_RELEASE} or move to schemaVersion \"{current}\""
        )
    }

    fn current_fhr_version(&self) -> String {
        self.current_version("FHR").unwrap_or_default().to_owned()
    }

    /// The V5 near-miss note for `value`. Under a V8 reading (`v8`) only
    /// the type-mismatch note is given, without "against the current
    /// schema", since V8 names the release it reads.
    fn near_miss_warning(&self, value: &str, v8: bool) -> Option<String> {
        if self.parse(value).is_some() {
            return None;
        }
        let lowered = value.to_lowercase();
        if !(lowered.starts_with(&W3ID_PREFIX.to_lowercase())
            || lowered.starts_with(&RAW_PREFIX.to_lowercase()))
        {
            return None;
        }
        if let Some(kind) = near_miss_type(&lowered) {
            if v8 {
                return Some(format!(
                    "schema {} is not a FAIR-bioHeaders schema URL; read as FHR, not {kind} (rule V5)",
                    py_repr(value)
                ));
            }
            return Some(format!(
                "schema {} is not a FAIR-bioHeaders schema URL; read as FHR, not {kind}, against the current schema (rule V5)",
                py_repr(value)
            ));
        }
        if v8 {
            return None;
        }
        let message = format!(
            "schema {} is not a FAIR-bioHeaders schema URL; read as FHR against the current schema (rule V5)",
            py_repr(value)
        );
        let suggestion = format!("{W3ID_PREFIX}fhr/{}", self.profile.current_release);
        Some(format!("{message}; did you mean {}?", py_repr(&suggestion)))
    }
}

/// A rule V8 reading (see [`Selector::earlier_major`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierMajor {
    /// FHR, FHP or FHGFF3.
    pub header_type: String,
    /// The record's `schemaVersion`.
    pub stated: String,
    /// The `schema` value when V5 reads it as FHR; `None` for raw-main.
    pub schema: Option<String>,
    /// The release read.
    pub release: String,
    /// Its file of the type.
    pub file: String,
    /// Its contract version of the type.
    pub contract: String,
    /// The current contract version of the type.
    pub current: String,
}

impl EarlierMajor {
    /// The V8 warning, worded as SCHEMA-VERSIONS V8.
    pub fn warning(&self) -> String {
        // The value is quoted as every other message quotes a record's
        // `schema` (a control character or bidi mark is escaped, not
        // written into the message).
        let via = match &self.schema {
            None => "via the raw-main schema URL".to_owned(),
            Some(value) => format!("with schema {}", py_repr(value)),
        };
        // The record is held to its stated version, read with the
        // release's contract (review decision b): "read as FHGFF3 1.0
        // (v0.8.0)", not the release's own 1.2.
        format!(
            "schemaVersion \"{}\" {via} is read as {} {} ({}); cite {W3ID_PREFIX}{}/{} or move to schemaVersion \"{}\"",
            self.stated,
            self.header_type,
            self.stated,
            self.release,
            self.header_type.to_lowercase(),
            self.release,
            self.current
        )
    }
}

/// `^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$` as (major, minor); `None` otherwise
/// (or when a part does not fit in 64 bits, which no contract states).
fn major_minor(text: &str) -> Option<(u64, u64)> {
    let (major, minor) = text.split_once('.')?;
    let part = |p: &str| -> Option<u64> {
        let digits = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        if !digits || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        p.parse().ok()
    };
    Some((part(major)?, part(minor)?))
}

/// Whether `text`, read as `^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$`, is at
/// least `(major, minor)` (canonical digit strings), compared as numbers of
/// any size: a longer canonical digit string is the larger number, and two
/// of equal length compare as text. `false` when `text` is not of that form.
fn version_at_least(text: &str, (major, minor): (&str, &str)) -> bool {
    let Some((m, n)) = text.split_once('.') else {
        return false;
    };
    let canonical = |p: &str| {
        !p.is_empty()
            && p.bytes().all(|b| b.is_ascii_digit())
            && !(p.len() > 1 && p.starts_with('0'))
    };
    if !canonical(m) || !canonical(n) {
        return false;
    }
    let number = |a: &str, b: &str| a.len().cmp(&b.len()).then_with(|| a.cmp(b));
    number(m, major).then_with(|| number(n, minor)) != std::cmp::Ordering::Less
}

/// `vX.Y.Z` as numbers, for ordering releases.
fn release_key(tag: &str) -> Vec<u64> {
    tag.trim_start_matches('v')
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

/// `(?:^|[/._-])(fhp|fhgff3|fht)(?:[/._-]|$)` on the lower-cased value.
fn near_miss_type(lowered: &str) -> Option<&'static str> {
    let bytes = lowered.as_bytes();
    let sep = |b: u8| matches!(b, b'/' | b'.' | b'_' | b'-');
    let mut best: Option<(usize, &'static str)> = None;
    for (word, kind) in [("fhp", "FHP"), ("fhgff3", "FHGFF3"), ("fht", "FHT")] {
        let mut start = 0;
        while let Some(found) = lowered[start..].find(word) {
            let index = start + found;
            let before_ok = index == 0 || sep(bytes[index - 1]);
            let end = index + word.len();
            let after_ok = end == bytes.len() || sep(bytes[end]);
            if before_ok && after_ok {
                if best.is_none_or(|(i, _)| index < i) {
                    best = Some((index, kind));
                }
                break;
            }
            start = index + 1;
        }
    }
    best.map(|(_, k)| k)
}

fn type_name(kind: &str) -> String {
    match kind {
        "fhr" => "FHR",
        "fhp" => "FHP",
        "fhgff3" => "FHGFF3",
        _ => "FHT",
    }
    .to_owned()
}

/// `v[0-9]+\.[0-9]+\.[0-9]+`
pub fn is_release(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('v') else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// `https://raw.githubusercontent.com/FAIR-bioHeaders/<repo>/(.+?)/(<file>)\.json`
fn parse_raw(value: &str, repositories: &[&str], files: &[&str]) -> Option<(String, String)> {
    let rest = value.strip_prefix(RAW_PREFIX)?;
    for repository in repositories {
        let Some(rest) = rest
            .strip_prefix(repository)
            .and_then(|r| r.strip_prefix('/'))
        else {
            continue;
        };
        for file in files {
            let suffix = format!("/{file}.json");
            if let Some(reference) = rest.strip_suffix(&suffix) {
                if !reference.is_empty() && !reference.contains('\n') {
                    return Some(((*file).to_owned(), reference.to_owned()));
                }
            }
        }
    }
    None
}

/// `https://w3id.org/fair-bioheaders/(<type>)/(vX.Y.Z)/?`
fn parse_w3id(value: &str, types: &[&str]) -> Option<(String, String)> {
    let rest = value.strip_prefix(W3ID_PREFIX)?;
    for kind in types {
        if let Some(release) = rest.strip_prefix(kind).and_then(|r| r.strip_prefix('/')) {
            let release = release.strip_suffix('/').unwrap_or(release);
            if is_release(release) {
                return Some(((*kind).to_owned(), release.to_owned()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selector(profile: &str, draft: bool) -> Selector {
        Selector::new(Bundle::load(), Profile::load(profile).unwrap(), draft)
    }

    fn file(choice: Choice) -> String {
        match choice {
            Choice::Selected { file, .. } => file,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn v1_to_v5() {
        let s = selector("python", false);
        let raw = |r: &str, f: &str| {
            format!(
                "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/{r}/{f}.json"
            )
        };
        assert_eq!(file(s.select(Some(&raw("main", "fhr")))), "fhr-2.1.json");
        assert_eq!(file(s.select(Some(&raw("v0.4.0", "fhp")))), "fhp-1.0.json");
        assert_eq!(
            file(s.select(Some("https://w3id.org/fair-bioheaders/fhr/v0.3.1/"))),
            "fhr-1.json"
        );
        assert_eq!(
            file(s.select(Some("https://example.org/x"))),
            "fhr-2.1.json"
        );
        assert!(matches!(
            s.select(Some(&raw("v9.9.9", "fhr"))),
            Choice::Unsupported { .. }
        ));
        assert!(matches!(
            s.select(Some(&raw("refs/heads/main", "fhr"))),
            Choice::Unsupported { .. }
        ));
        assert!(matches!(
            s.select(Some(&raw("v0.3.0", "fhp"))),
            Choice::Unsupported { .. }
        ));
    }

    #[test]
    fn profile_does_not_widen() {
        let narrow = selector("test-narrow", false);
        let url = "https://w3id.org/fair-bioheaders/fhr/v0.8.0";
        assert!(matches!(
            narrow.select(Some(url)),
            Choice::OutsideProfile { .. }
        ));
        assert!(!narrow.shared_fht_available());
        assert_eq!(file(narrow.select(Some("https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhp.json"))), "fhp-1.2.json");
    }

    #[test]
    fn draft_lane_only_when_enabled() {
        assert_eq!(
            selector("python", false).header_type(Some(&Value::String(FHT_DRAFT_RAW.into()))),
            "FHR"
        );
        let s = selector("python", true);
        assert_eq!(file(s.select(Some(FHT_DRAFT_RAW))), "fht-draft.json");
    }

    /// A bundled release that a profile does not list: `OutsideProfile` once
    /// it is tagged, and V4 with the unchanged message while it is only
    /// prepared (specs/020 FR-002).
    #[test]
    fn prepared_release_is_unsupported_outside_its_profile() {
        let with = |id: &str, prepared: bool| {
            let mut bundle = Bundle::load();
            bundle.prepared.clear();
            if prepared {
                bundle.prepared.insert("v1.0.0".into(), "0".repeat(40));
            }
            Selector::new(bundle, Profile::load(id).unwrap(), false)
        };
        let s = with("python", true);
        let tagged = with("python", false);
        for (kind, url) in [
            ("FHR", "https://w3id.org/fair-bioheaders/fhr/v1.0.0"),
            ("FHP", "https://w3id.org/fair-bioheaders/fhp/v1.0.0"),
            (
                "FHGFF3",
                "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/v1.0.0/fhgff3.json",
            ),
        ] {
            let Choice::Unsupported {
                header_type,
                message,
            } = s.select(Some(url))
            else {
                panic!("{url}")
            };
            assert_eq!(header_type, kind);
            assert!(message.ends_with(", v0.7.0, v0.8.0)"), "{message}");
            assert!(!message.contains("v1.0.0)"), "{message}");
            let Choice::OutsideProfile {
                header_type,
                release,
                message,
            } = tagged.select(Some(url))
            else {
                panic!("{url}")
            };
            assert_eq!((header_type.as_str(), release.as_str()), (kind, "v1.0.0"));
            assert!(
                message.contains("is outside the python support profile"),
                "{message}"
            );
        }
        // A tagged release outside a profile is still reported as such.
        assert!(matches!(
            selector("test-narrow", false)
                .select(Some("https://w3id.org/fair-bioheaders/fhr/v0.8.0")),
            Choice::OutsideProfile { .. }
        ));
        assert!(matches!(
            with("test-narrow", true).select(Some("https://w3id.org/fair-bioheaders/fhr/v1.0.0")),
            Choice::Unsupported { .. }
        ));
    }

    /// specs/020: the default `family-1` profile selects the v1.0.0
    /// contracts by raw-main (V1), V5 and the versioned URLs (V2, V3).
    #[test]
    fn family_1_reads_v1_0_0() {
        let s = selector("family-1", false);
        let selected = |url: &str| match s.select(Some(url)) {
            Choice::Selected {
                file,
                release,
                rule,
                ..
            } => (file, release, rule),
            other => panic!("{url}: {other:?}"),
        };
        assert_eq!(
            selected("https://w3id.org/fair-bioheaders/fhr/v1.0.0"),
            ("fhr-3.0.json".into(), "v1.0.0".into(), "V3")
        );
        assert_eq!(
            selected("https://w3id.org/fair-bioheaders/fht/v1.0.0"),
            ("fht-1.0.json".into(), "v1.0.0".into(), "V3")
        );
        assert_eq!(
            selected(
                "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/v1.0.0/fhp.json"
            ),
            ("fhp-2.0.json".into(), "v1.0.0".into(), "V2")
        );
        assert_eq!(
            selected(
                "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json"
            ),
            ("fhr-3.0.json".into(), "v1.0.0".into(), "V1")
        );
        assert_eq!(
            selected("https://example.org/profile.json"),
            ("fhr-3.0.json".into(), "v1.0.0".into(), "V5")
        );
        assert_eq!(
            selected("https://w3id.org/fair-bioheaders/fhr/v0.8.0"),
            ("fhr-2.1.json".into(), "v0.8.0".into(), "V3")
        );
    }

    const RAW_MAIN: &str =
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/";

    fn record(schema: &str, version: Value) -> Value {
        Value::Object(vec![
            ("schema".into(), Value::String(schema.into())),
            ("schemaVersion".into(), version),
        ])
    }

    fn text(version: &str) -> Value {
        Value::String(version.into())
    }

    fn chosen(s: &Selector, record: &Value) -> (String, String, &'static str) {
        match s.select_record(record) {
            Choice::Selected {
                file,
                release,
                rule,
                ..
            } => (file, release, rule),
            other => panic!("{other:?}"),
        }
    }

    /// SCHEMA-VERSIONS V8 under `family-1`: a raw-main record (either
    /// repository name) or a V5 FHR value that states an earlier major reads
    /// as that major's last release carrying the stated minor.
    #[test]
    fn v8_reads_an_earlier_major() {
        let s = selector("family-1", false);
        let v8 = |file: &str| (file.to_owned(), "v0.8.0".to_owned(), "V8");
        let fhr = format!("{RAW_MAIN}fhr.json");
        let old_name =
            "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json";
        for version in ["2.0", "2.1"] {
            assert_eq!(chosen(&s, &record(&fhr, text(version))), v8("fhr-2.1.json"));
            assert_eq!(
                chosen(&s, &record(old_name, text(version))),
                v8("fhr-2.1.json")
            );
            assert_eq!(
                chosen(
                    &s,
                    &record("https://example.org/my-profile.json", text(version))
                ),
                v8("fhr-2.1.json")
            );
        }
        for kind in ["fhp", "fhgff3"] {
            let url = format!("{RAW_MAIN}{kind}.json");
            for version in ["1.0", "1.1", "1.2"] {
                assert_eq!(
                    chosen(&s, &record(&url, text(version))),
                    v8(&format!("{kind}-1.2.json"))
                );
            }
            // No release carries 1.5: V1 applies, the current schema rejects it.
            assert_eq!(
                chosen(&s, &record(&url, text("1.5"))),
                (format!("{kind}-2.0.json"), "v1.0.0".into(), "V1")
            );
        }
        let v1 = ("fhr-3.0.json".to_owned(), "v1.0.0".to_owned(), "V1");
        // Not covered: a version no release carries, leading zeros, the
        // current major, the FHR 1 strings and a number.
        for version in [
            "2.5", "2.01", "02.1", "3.0", "1.0", "1", "2.", ".1", "2.1 ", "",
        ] {
            assert_eq!(chosen(&s, &record(&fhr, text(version))), v1, "{version:?}");
        }
        let number = Value::Number(crate::value::Number::parse_decimal("2.1").unwrap());
        assert_eq!(chosen(&s, &record(&fhr, number)), v1);
        let v5 = ("fhr-3.0.json".to_owned(), "v1.0.0".to_owned(), "V5");
        assert_eq!(
            chosen(&s, &record("https://example.org/x", text("2.5"))),
            v5
        );
        // Never a versioned URL (V2, V3), the number 1 (V6) or a draft (V7).
        assert_eq!(
            chosen(
                &s,
                &record("https://w3id.org/fair-bioheaders/fhr/v1.0.0", text("2.1"))
            ),
            ("fhr-3.0.json".into(), "v1.0.0".into(), "V3")
        );
        assert_eq!(
            chosen(
                &s,
                &record(
                    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/v1.0.0/fhr.json",
                    text("2.1")
                )
            ),
            ("fhr-3.0.json".into(), "v1.0.0".into(), "V2")
        );
        let one = Value::Number(crate::value::Number::parse_int("1").unwrap());
        assert_eq!(
            chosen(&s, &record(&fhr, one)),
            ("fhr-1.json".into(), "v0.3.1".into(), "V6")
        );
        let draft = selector("family-1", true);
        assert_eq!(chosen(&draft, &record(FHT_DRAFT_RAW, text("0.1"))).2, "V7");
        // FHT has no earlier major; a V4 raw ref is not V5.
        assert_eq!(
            chosen(&s, &record(&format!("{RAW_MAIN}fht.json"), text("0.9"))).2,
            "V1"
        );
        assert!(matches!(
            s.select_record(&record(
                "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/dev/fhr.json",
                text("2.1")
            )),
            Choice::Unsupported { .. }
        ));
        // An absent or non-string schema is not a V8 value.
        let absent = Value::Object(vec![("schemaVersion".into(), text("2.1"))]);
        assert_eq!(chosen(&s, &absent), v5);
    }

    /// The V8 warning has the SCHEMA-VERSIONS V8 wording.
    #[test]
    fn v8_warning() {
        let s = selector("family-1", false);
        let warnings = |r: &Value| s.warnings(r);
        assert_eq!(
            warnings(&record(&format!("{RAW_MAIN}fhr.json"), text("2.1"))),
            vec![(
                "V8",
                "schemaVersion \"2.1\" via the raw-main schema URL is read as FHR 2.1 (v0.8.0); \
                 cite https://w3id.org/fair-bioheaders/fhr/v0.8.0 or move to schemaVersion \"3.0\""
                    .to_owned()
            )]
        );
        assert_eq!(
            warnings(&record("https://example.org/my-profile.json", text("2.1"))),
            vec![(
                "V8",
                "schemaVersion \"2.1\" with schema 'https://example.org/my-profile.json' is read as FHR \
                 2.1 (v0.8.0); cite https://w3id.org/fair-bioheaders/fhr/v0.8.0 or move to schemaVersion \"3.0\""
                    .to_owned()
            )]
        );
        assert_eq!(
            warnings(&record(&format!("{RAW_MAIN}fhgff3.json"), text("1.0"))),
            vec![(
                "V8",
                "schemaVersion \"1.0\" via the raw-main schema URL is read as FHGFF3 1.0 (v0.8.0); \
                 cite https://w3id.org/fair-bioheaders/fhgff3/v0.8.0 or move to schemaVersion \"2.0\""
                    .to_owned()
            )]
        );
        assert!(warnings(&record(&format!("{RAW_MAIN}fhr.json"), text("3.0"))).is_empty());
        // V6 names the current FHR contract version (from the contracts table).
        let one = record(
            &format!("{RAW_MAIN}fhr.json"),
            Value::Number(crate::value::Number::parse_int("1").unwrap()),
        );
        assert!(
            warnings(&one)[0]
                .1
                .ends_with("move to schemaVersion \"3.0\"")
        );
        assert!(
            selector("python", false).warnings(&one)[0]
                .1
                .ends_with("move to schemaVersion \"2.1\"")
        );
    }

    /// The host line `TYPE: warning: message` for V8 equals the
    /// SCHEMA-VERSIONS examples (spec #331 at 28d47cd) byte for byte.
    #[test]
    fn v8_matches_the_schema_versions_examples() {
        let s = selector("family-1", false);
        let line = |r: &Value| {
            let (warnings, choice) = s.select_record_and_warn(r);
            let Choice::Selected {
                header_type, rule, ..
            } = choice
            else {
                panic!("not selected: {choice:?}");
            };
            assert_eq!(rule, "V8");
            assert_eq!(warnings.len(), 1, "{warnings:?}");
            format!("{header_type}: warning: {}", warnings[0].1)
        };
        assert_eq!(
            line(&record(&format!("{RAW_MAIN}fhgff3.json"), text("1.0"))),
            "FHGFF3: warning: schemaVersion \"1.0\" via the raw-main schema URL is read as FHGFF3 1.0 (v0.8.0); cite https://w3id.org/fair-bioheaders/fhgff3/v0.8.0 or move to schemaVersion \"2.0\""
        );
        assert_eq!(
            line(&record("https://example.org/my-profile.json", text("2.1"))),
            "FHR: warning: schemaVersion \"2.1\" with schema 'https://example.org/my-profile.json' is read as FHR 2.1 (v0.8.0); cite https://w3id.org/fair-bioheaders/fhr/v0.8.0 or move to schemaVersion \"3.0\""
        );
    }

    /// Review L1: a V8 reading carries one warning; the V5 near-miss that
    /// would say "read as FHR against the current schema" is not added.
    #[test]
    fn v8_suppresses_the_near_miss() {
        let s = selector("family-1", false);
        for schema in [
            "https://w3id.org/fair-bioheaders/fhr/v0.8.0/fhr.json",
            "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.yaml",
        ] {
            let r = record(schema, text("2.1"));
            let warnings = s.warnings(&r);
            assert_eq!(warnings.len(), 1, "{schema}: {warnings:?}");
            assert_eq!(warnings[0].0, "V8", "{schema}");
            assert_eq!(
                chosen(&s, &r),
                ("fhr-2.1.json".into(), "v0.8.0".into(), "V8")
            );
            // Without V8 the near-miss stays.
            let r = record(schema, text("3.0"));
            let warnings = s.warnings(&r);
            assert_eq!(warnings.len(), 1, "{schema}: {warnings:?}");
            assert_eq!(warnings[0].0, "V5", "{schema}");
            assert!(warnings[0].1.contains("did you mean"), "{schema}");
        }
        // Review round 2 (L-A): a type mismatch keeps its note under V8,
        // without "against the current schema" or a v1.0.0 suggestion.
        for (schema, kind) in [
            ("https://w3id.org/fair-bioheaders/fhp/2.0.0", "FHP"),
            (
                "https://w3id.org/fair-bioheaders/fhp/v0.8.0/fhp.json",
                "FHP",
            ),
            ("https://w3id.org/fair-bioheaders/fhgff3/2.0.0", "FHGFF3"),
            (FHT_DRAFT_RAW, "FHT"),
        ] {
            let r = record(schema, text("2.0"));
            let warnings = s.warnings(&r);
            assert_eq!(
                warnings,
                vec![
                    (
                        "V8",
                        format!(
                            "schemaVersion \"2.0\" with schema {} is read as FHR 2.0 (v0.8.0); \
                             cite https://w3id.org/fair-bioheaders/fhr/v0.8.0 or move to schemaVersion \"3.0\"",
                            py_repr(schema)
                        )
                    ),
                    (
                        "V5",
                        format!(
                            "schema {} is not a FAIR-bioHeaders schema URL; read as FHR, not {kind} (rule V5)",
                            py_repr(schema)
                        )
                    ),
                ],
                "{schema}"
            );
            assert_eq!(
                chosen(&s, &r),
                ("fhr-2.1.json".into(), "v0.8.0".into(), "V8")
            );
            // Without V8 the full near-miss note stays.
            let warnings = s.warnings(&record(schema, text("3.0")));
            assert_eq!(warnings.len(), 1, "{schema}: {warnings:?}");
            assert!(
                warnings[0].1.ends_with(&format!(
                    "read as FHR, not {kind}, against the current schema (rule V5)"
                )),
                "{schema}: {warnings:?}"
            );
        }
        // The engine's single-pass selection agrees with the two calls.
        let r = record(
            "https://w3id.org/fair-bioheaders/fhr/v0.8.0/fhr.json",
            text("2.1"),
        );
        assert_eq!(
            s.select_record_and_warn(&r),
            (s.warnings(&r), s.select_record(&r))
        );
    }

    /// P7 review: the R11 version comparison works on digit strings, so a
    /// version beyond 64 bits still compares as a number.
    #[test]
    fn version_at_least_compares_numbers_of_any_size() {
        for (text, expected) in [
            ("3.0", true),
            ("3.1", true),
            ("3.10", true),
            ("10.0", true),
            ("2.9", false),
            ("2.99999999999999999999", false),
            ("3.99999999999999999999", true),
            ("99999999999999999999.0", true),
            ("0.0", false),
            ("03.0", false),
            ("3.00", false),
            ("3", false),
            ("3.0.0", false),
            ("+3.0", false),
            (" 3.0", false),
            ("3.", false),
            (".0", false),
            ("", false),
        ] {
            assert_eq!(version_at_least(text, ("3", "0")), expected, "{text}");
        }
        assert!(version_at_least("2.0", ("2", "0")));
        assert!(!version_at_least("1.99", ("2", "0")));
    }

    /// Review L2: the V5 value is quoted and escaped as in every other
    /// message, never written raw.
    #[test]
    fn v8_warning_quotes_the_value() {
        let s = selector("family-1", false);
        for (value, quoted) in [
            ("a\nb", "'a\\nb'"),
            ("\u{1b}[31mred", "'\\x1b[31mred'"),
            ("x\u{202e}y", "'x\\u202ey'"),
            ("", "''"),
        ] {
            let warning = s.warnings(&record(value, text("2.1")))[0].1.clone();
            assert!(
                warning.contains(&format!("with schema {quoted} is read as FHR 2.1")),
                "{value:?}: {warning}"
            );
            assert!(
                !warning.contains('\n')
                    && !warning.contains('\u{1b}')
                    && !warning.contains('\u{202e}')
            );
        }
        let long = "x".repeat(200_000);
        let warning = s.warnings(&record(&long, text("2.1")))[0].1.clone();
        assert!(warning.contains(&format!("with schema '{long}' is read")));
    }

    /// V8 never widens a profile: `python` and `test-narrow` have no earlier
    /// major than their current one with a release, so V1/V5 apply.
    #[test]
    fn v8_never_applies_to_released_profiles() {
        for id in ["python", "test-narrow"] {
            let s = selector(id, false);
            for kind in ["fhr", "fhp", "fhgff3"] {
                for version in ["0.9", "1.0", "1.2", "2.0", "2.1"] {
                    let r = record(&format!("{RAW_MAIN}{kind}.json"), text(version));
                    assert_eq!(chosen(&s, &r).2, "V1", "{id} {kind} {version}");
                    assert!(s.warnings(&r).is_empty(), "{id} {kind} {version}");
                }
            }
            let r = record("https://example.org/x", text("1.0"));
            assert_eq!(chosen(&s, &r).2, "V5", "{id}");
        }
    }

    /// V8 skips prepared releases and takes the highest release carrying a
    /// minor at least the stated one.
    #[test]
    fn v8_skips_prepared_releases() {
        let mut bundle = Bundle::load();
        bundle.prepared.insert("v0.8.0".into(), "0".repeat(40));
        let s = Selector::new(bundle, Profile::load("family-1").unwrap(), false);
        let fhr = format!("{RAW_MAIN}fhr.json");
        assert_eq!(
            chosen(&s, &record(&fhr, text("2.0"))),
            ("fhr-2.1.json".into(), "v0.7.0".into(), "V8")
        );
        // With every 2.x release out of the profile, V1 applies unchanged.
        let mut profile = Profile::load("family-1").unwrap();
        profile
            .releases
            .retain(|r| r == "v1.0.0" || r.starts_with("v0.3"));
        let s = Selector::new(Bundle::load(), profile, false);
        assert_eq!(chosen(&s, &record(&fhr, text("2.1"))).2, "V1");
        assert!(s.warnings(&record(&fhr, text("2.1"))).is_empty());
    }

    #[test]
    fn bundle_records_prepared_releases_and_contract_versions() {
        let bundle = Bundle::load();
        // Prepared releases (v1.0.0 until its tag refresh) are bundled rows
        // with a full commit.
        for (tag, commit) in &bundle.prepared {
            assert!(bundle.releases.contains_key(tag), "{tag}");
            assert!(
                commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
                "{tag}"
            );
        }
        let version = |file: &str| bundle.contracts.get(file).cloned().unwrap();
        assert_eq!(version("fhr-3.0.json"), ("FHR".into(), "3.0".into()));
        assert_eq!(version("fhp-2.0.json"), ("FHP".into(), "2.0".into()));
        assert_eq!(version("fhgff3-2.0.json"), ("FHGFF3".into(), "2.0".into()));
        assert_eq!(version("fhr-2.1.json"), ("FHR".into(), "2.1".into()));
        assert_eq!(version("fhr-1.json"), ("FHR".into(), "1".into()));
        // Every file a release row names has a contract version, and only those.
        let named: std::collections::BTreeSet<&String> = bundle
            .releases
            .values()
            .flat_map(|row| row.values())
            .collect();
        let listed: std::collections::BTreeSet<&String> = bundle.contracts.keys().collect();
        assert_eq!(named, listed);
        // Released profiles keep their current release; family-1 reads v1.0.0.
        assert_eq!(Profile::load("python").unwrap().current_release, "v0.8.0");
        assert_eq!(Profile::load("family-1").unwrap().current_release, "v1.0.0");
    }

    /// Review M5: an engine compiles only what its profile can select; the
    /// `python` profile compiles exactly the files it did before v1.0.0 was
    /// bundled, `family-1` adds the three v1.0.0 files.
    #[test]
    fn profile_files_follow_the_profile() {
        let bundle = Bundle::load();
        let files = |id: &str| profile_files(&bundle, &Profile::load(id).unwrap());
        let before: std::collections::BTreeSet<String> = [
            "fhgff3-1.0.json",
            "fhgff3-1.1.json",
            "fhgff3-1.2.json",
            "fhp-1.0.json",
            "fhp-1.1.json",
            "fhp-1.2.json",
            "fhr-1.json",
            "fhr-2.0.json",
            "fhr-2.1.json",
            "fht-1.0.json",
            "fht-draft.json",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(files("python"), before);
        let v1 = files("family-1");
        assert_eq!(v1.difference(&before).count(), 3);
        assert!(v1.contains("fhr-3.0.json") && v1.is_superset(&before));
        let narrow = files("test-narrow");
        assert!(!narrow.contains("fht-1.0.json") && !narrow.contains("fht-draft.json"));
        assert!(!narrow.contains("fhr-3.0.json"));
    }

    #[test]
    fn every_fhgm_base_is_compiled_for_every_profile() {
        let bundle = Bundle::load();
        let bases = fhgm_base_files();
        assert!(!bases.is_empty());
        // A profile without the FHGFF3 releases the registry names still
        // gets their bases (the FHGM lane does not go through the selector).
        let mut bare = Profile::load("test-narrow").unwrap();
        bare.releases.clear();
        bare.current_release = "v0.3.0".into();
        for profile in fair_bioheaders_tools_bundles::PROFILES
            .iter()
            .map(|(id, _)| Profile::load(id).unwrap())
            .chain(std::iter::once(bare))
        {
            let files = profile_files(&bundle, &profile);
            assert!(files.is_superset(&bases), "{}: {files:?}", profile.id);
            let schemas = crate::schema::Schemas::compile_files(&files).unwrap();
            for base in &bases {
                assert!(schemas.compiled(base).is_some(), "{}: {base}", profile.id);
            }
        }
    }

    #[test]
    fn unsupported_message_matches_python() {
        let s = selector("python", false);
        let Choice::Unsupported { message, .. } =
            s.select(Some("https://w3id.org/fair-bioheaders/fhp/v0.3.0"))
        else {
            panic!()
        };
        assert_eq!(
            message,
            "unsupported schema version: 'https://w3id.org/fair-bioheaders/fhp/v0.3.0' (this tool has FHP schemas for main (v0.8.0), v0.4.0, v0.4.1, v0.4.2, v0.5.0, v0.6.0, v0.6.1, v0.7.0, v0.8.0)"
        );
    }
}
