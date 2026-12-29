// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The registry: the bundled contracts, checked and compiled once.

use super::*;

pub(super) struct Registry {
    json: Json,
}

pub(super) static REGISTRY: OnceLock<Registry> = OnceLock::new();

fn registry() -> &'static Registry {
    REGISTRY.get_or_init(|| Registry {
        json: serde_json::from_str(fair_bioheaders_tools_bundles::FHGM_REGISTRY)
            .expect("the bundled FHGM registry is valid JSON"),
    })
}

impl Registry {
    fn entry(&self, contract: FhgmContract) -> &Json {
        match contract {
            FhgmContract::Native => &self.json["modelContracts"]["FHGM"],
            FhgmContract::Draft => &self.json["drafts"]["FHGM"],
        }
    }
}

/// This engine's copy of one FHGM lane, as JSON text, for a caller that
/// carries its own copy (the Tools-Python package) to compare before it
/// trusts the engine's verdicts: `{"contract": "native" | "draft",
/// "entry": <the registry entry, verbatim>, "sha256": {<file>: <hex>}}`.
///
/// `entry` is `modelContracts.FHGM` (native) or `drafts.FHGM` (draft) of
/// the bundled registry: the base rows (`ref`, `schemaUrls`, `sha256`,
/// `file`), the contract file rows, provenance and limits. `sha256` holds,
/// for every `file` the entry names (the transport overlay, the record
/// contract and each base), the SHA-256 of the bytes this build carries
/// under that name (`null` when it carries none), whatever the row
/// records. Any difference from the caller's copy (a changed or extra
/// row, a changed overlay) means the engine may judge otherwise. Compare
/// the parsed values: the entry keeps the registry's key order.
pub fn fhgm_bundle_json(contract: FhgmContract) -> &'static str {
    static TEXT: OnceLock<[String; 2]> = OnceLock::new();
    let texts = TEXT.get_or_init(|| {
        [FhgmContract::Native, FhgmContract::Draft].map(|contract| {
            let entry = registry().entry(contract);
            let mut names: Vec<&str> = Vec::new();
            if let Some(files) = entry.get("files").and_then(Json::as_object) {
                names.extend(files.values().filter_map(|r| r.get("file")?.as_str()));
            }
            if let Some(bases) = entry.get("bases").and_then(Json::as_array) {
                names.extend(bases.iter().filter_map(|r| r.get("file")?.as_str()));
            }
            let mut sha256 = serde_json::Map::new();
            for name in names {
                let bytes = fair_bioheaders_tools_bundles::fhgm_file(name).or_else(|| {
                    fair_bioheaders_tools_bundles::schema(
                        name.strip_prefix("schemas/").unwrap_or(name),
                    )
                });
                sha256.insert(
                    name.to_owned(),
                    bytes.map_or(Json::Null, |b| Json::String(hex_sha256(b))),
                );
            }
            let label = match contract {
                FhgmContract::Native => "native",
                FhgmContract::Draft => "draft",
            };
            let mut out = serde_json::Map::new();
            out.insert("contract".into(), Json::String(label.into()));
            out.insert("entry".into(), entry.clone());
            out.insert("sha256".into(), Json::Object(sha256));
            serde_json::to_string(&Json::Object(out)).expect("JSON values serialise")
        })
    });
    match contract {
        FhgmContract::Native => &texts[0],
        FhgmContract::Draft => &texts[1],
    }
}

pub(super) fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(super) fn text_of(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        Json::Null => "None".into(),
        other => other.to_string(),
    }
}

/// The selected entry, after the reference's provenance check of a native row.
pub(super) fn active_entry(contract: FhgmContract) -> Result<&'static Json, FhgmError> {
    let entry = registry().entry(contract);
    if contract == FhgmContract::Native
        && (entry.get("modelContractVersion").and_then(Json::as_str) != Some("0.1")
            || entry.get("status").and_then(Json::as_str) != Some("released"))
    {
        return Err(FhgmError::Lane(
            "invalid bundled FHGM native model provenance".into(),
        ));
    }
    Ok(entry)
}

pub(super) fn lane_label(contract: FhgmContract) -> &'static str {
    match contract {
        FhgmContract::Native => "FHGM model 0.1",
        FhgmContract::Draft => "FHGM draft lane",
    }
}

/// The reference's `draft_warning()`: the selected contract's disclosure.
pub(super) fn disclosure(entry: &Json) -> Option<String> {
    let rows = entry.get("files").and_then(Json::as_object);
    if entry.get("status").and_then(Json::as_str) == Some("released") {
        let record = rows.and_then(|r| r.get("record"));
        let field = |v: Option<&Json>, key: &str| {
            v.and_then(|v| v.get(key))
                .map(text_of)
                .unwrap_or_else(|| "None".into())
        };
        return Some(format!(
            "native FHGM model contract 0.1; {}; release {} commit {}, sha256 {}; implementation opt-in via \
             {DRAFT_ENV}; model validation is separate from feature syntax and biology",
            field(Some(entry), "identifier"),
            field(Some(entry), "release"),
            field(record, "revision"),
            field(record, "sha256"),
        ));
    }
    let mut kinds: Vec<(&String, &Json)> = rows.map(|r| r.iter().collect()).unwrap_or_default();
    kinds.sort_by(|a, b| a.0.cmp(b.0));
    let parts: Vec<String> = kinds
        .iter()
        .filter_map(|(kind, row)| {
            let revision = row
                .get("revision")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())?;
            let sha = row
                .get("sha256")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())?;
            Some(format!(
                "{kind} commit {revision}, sha256 {sha} of those bytes"
            ))
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    let tail = entry
        .get("suite")
        .and_then(|s| s.get("revision"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(|r| format!("; its suite is pinned apart from it at commit {r}"))
        .unwrap_or_default();
    Some(format!(
        "{MODELS} records were read against the bundled FHGM draft contract ({}{tail}) - development bytes, \
         distinct from the published native contract, opt-in via {DRAFT_ENV} (see docs/FHGM-DRAFT-LANE.md)",
        parts.join("; ")
    ))
}

/// The reference's `_warn_draft`: the historical replay's warning, or none.
pub(super) fn draft_warning(entry: &Json) -> Option<String> {
    if entry.get("status").and_then(Json::as_str) == Some("released") {
        return None;
    }
    let files = entry.get("files");
    let revision = |kind: &str| {
        files
            .and_then(|f| f.get(kind))
            .and_then(|r| r.get("revision"))
            .map(text_of)
            .unwrap_or_else(|| "None".into())
    };
    let checker = entry.get("suite").and_then(|s| s.get("checker"));
    let checker_field = |key: &str| {
        checker
            .and_then(|c| c.get(key))
            .map(text_of)
            .unwrap_or_else(|| "None".into())
    };
    Some(format!(
        "Historical FHGM V7 replay reads the owning development snapshot on {REPOSITORY} (record contract commit \
         {}, transport overlay commit {}); this snapshot has no release-form identity and is distinct from \
         native0.1; checker semantics are matched to commit {} (sha256 {}); historical replay is not published \
         native selection (FAIR-bioHeaders-Tools#135)",
        revision("record"),
        revision("transport"),
        checker_field("revision"),
        checker_field("sha256"),
    ))
}

pub(super) fn contract_identity(entry: &Json) -> Json {
    let mut out = serde_json::Map::new();
    for key in ["status", "modelContractVersion", "identifier", "release"] {
        out.insert(key.into(), entry.get(key).cloned().unwrap_or(Json::Null));
    }
    out.insert(
        "record".into(),
        entry
            .get("files")
            .and_then(|f| f.get("record"))
            .cloned()
            .unwrap_or(Json::Null),
    );
    Json::Object(out)
}

/// The compiled validator of one pinned FHGM contract, digest-checked.
pub(super) fn pinned(
    entry: &Json,
    kind: &str,
) -> Result<(&'static Validator, &'static Json), FhgmError> {
    let row = entry.get("files").and_then(|f| f.get(kind));
    let Some(name) = row.and_then(|r| r.get("file")).and_then(Json::as_str) else {
        return Err(FhgmError::Lane(format!(
            "schemas/bundled.json carries no selected FHGM artifact row for {}",
            yaml::py_repr(kind)
        )));
    };
    let compiled = compiled_contract(name)?;
    let recorded = row.and_then(|r| r.get("sha256")).and_then(Json::as_str);
    if recorded != Some(compiled.2.as_str()) {
        return Err(FhgmError::Lane(format!(
            "the bundled FHGM {kind} bytes do not match their recorded digest"
        )));
    }
    Ok((&compiled.0, &compiled.1))
}

type Compiled = (Validator, Json, String);

type CompiledContracts = BTreeMap<&'static str, Result<Compiled, String>>;

/// Every bundled FHGM contract, compiled on first use.
pub(super) static CONTRACTS: OnceLock<CompiledContracts> = OnceLock::new();

fn compiled_contract(name: &str) -> Result<&'static Compiled, FhgmError> {
    let all = CONTRACTS.get_or_init(|| {
        fair_bioheaders_tools_bundles::FHGM_FILES
            .iter()
            .map(|(file, bytes)| {
                let compiled = serde_json::from_slice::<Json>(bytes)
                    .map_err(|e| e.to_string())
                    .and_then(|json| {
                        contract_validator_options()
                            .build(&json)
                            .map(|v| (v, json, hex_sha256(bytes)))
                            .map_err(|e| e.to_string())
                    });
                (*file, compiled)
            })
            .collect()
    });
    match all.get(name) {
        Some(Ok(compiled)) => Ok(compiled),
        Some(Err(e)) => Err(FhgmError::Engine(EngineError::Internal {
            message: format!("{name}: {e}"),
        })),
        None => Err(FhgmError::Lane(format!(
            "schemas/bundled.json names FHGM bytes {name} this build does not bundle"
        ))),
    }
}

/// The reference's `draft_validator`: the header contracts' corrected
/// `pattern` and `date`, plus `format: uri` by RFC 3986 `URI` as the
/// reference's environment checks it ([`is_uri`]).
fn contract_validator_options() -> jsonschema::ValidationOptions<'static> {
    schema::validator_options().with_format("uri", is_uri)
}
