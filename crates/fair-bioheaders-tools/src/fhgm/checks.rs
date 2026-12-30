// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Reading a snapshot, and the rules B1 and K1 to K6.

use super::*;

/// Python `str.strip()` white space.
fn py_space(c: char) -> bool {
    matches!(c, '\u{1c}'..='\u{1f}' | '\u{85}') || c.is_whitespace()
}

pub(super) fn py_strip(text: &str) -> &str {
    text.trim_matches(py_space)
}

/// `repr()` of a `str`: the reference shows a refused selection with it.
pub(super) fn py_repr_of_repr(text: &str) -> String {
    yaml::py_repr(&yaml::py_repr(text))
}

/// `shown(value)`: `repr` of a decoded header value (`None` when absent).
pub(super) fn shown(value: Option<&Value>) -> String {
    match value {
        None => "None".into(),
        Some(v) => schema::py_value_repr(v),
    }
}

/// `parse_snapshot`: the header document of the carrier's exact bytes.
/// Why a header document could not be loaded.
enum HeaderFailure {
    /// The reference raises (`header_text`'s `ValueError` or
    /// `UnicodeDecodeError`), or an engine limit.
    Raise(FhgmError),
    /// PyYAML refuses it: the message (the reference's when `exact`) and the
    /// PyYAML class where the engine's failure identifies it.
    Yaml {
        message: String,
        exact: bool,
        class: &'static str,
    },
    /// The document is not a mapping.
    NotObject,
    /// With the run's room armed, the YAML reader's check of a flow
    /// collection could not grow its tables (Tools#336): the message.
    OutOfMemory(String),
}

/// Frame the carrier's exact bytes (no decompression, as the reference's
/// library reads them): its header lines and its checksum scan, or the
/// framing `ValueError` the reference raises. The header limits are the
/// reader's, `in_memory_decompressed_bytes` included, so the first one
/// crossed is reported as verify reports it (Tools#319).
fn frame(engine: &Engine, data: &[u8]) -> Result<(Vec<Vec<u8>>, crate::checksum::Scan), FhgmError> {
    let mut framer = Framer::new(
        Kind::Gff3,
        engine.limit(LimitKind::HeaderBytes).unwrap_or(u64::MAX),
        engine.limit(LimitKind::HeaderLines).unwrap_or(u64::MAX),
    )
    .with_memory_limit(
        engine
            .limit(LimitKind::InMemoryDecompressedBytes)
            .unwrap_or(u64::MAX),
    );
    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut scan = crate::checksum::Scan::new(Kind::Gff3);
    let mut collect = |part: Part<'_>| {
        if let Part::Header(line, _) = part {
            lines.push(line.to_vec());
        }
        scan.part(&part);
    };
    let framed = framer
        .push(Some(data), &mut collect)
        .and_then(|()| framer.push(None, &mut collect));
    if let Err(e) = framed {
        let diagnostic = Diagnostic::new(e.code, e.message.clone());
        if diagnostic.code.starts_with("LIMIT.") {
            return Err(FhgmError::Limit(Box::new(diagnostic)));
        }
        return Err(FhgmError::Raised {
            python_type: "ValueError".into(),
            message: e.message,
            message_exact: true,
            divergences: Vec::new(),
        });
    }
    scan.finish();
    Ok((lines, scan))
}

/// `load_yaml("\n".join(header_text(line) ...))`. The reference reads NaN
/// and infinities here (no R13 check), and so does the engine.
fn load_header(engine: &Engine, lines: &[Vec<u8>]) -> Result<Value, HeaderFailure> {
    let mut texts = Vec::with_capacity(lines.len());
    for line in lines {
        match crate::header_report::header_text(line, Kind::Gff3.prefix()) {
            Ok(text) => texts.push(text),
            Err(message) => {
                let python_type = if message.starts_with("'utf-8' codec") {
                    "UnicodeDecodeError"
                } else {
                    "ValueError"
                };
                return Err(HeaderFailure::Raise(FhgmError::Raised {
                    python_type: python_type.into(),
                    message,
                    message_exact: true,
                    divergences: Vec::new(),
                }));
            }
        }
    }
    let text = texts.join("\n");
    if let Some((position, c)) = yaml::pyyaml_unprintable(&text) {
        return Err(HeaderFailure::Yaml {
            message: format!(
                "unacceptable character #x{:04x}: special characters are not allowed\n  in \"<unicode string>\", position {position}",
                u32::from(c)
            ),
            exact: true,
            class: "ReaderError",
        });
    }
    // The reader's check of a flow collection holds tables that grow with
    // every item, past `yaml_nodes` too, which the header's room (charged by
    // nodes up to that limit) does not cover: with the run's room armed they
    // grow fallibly, and running out is the run's out-of-memory error
    // (Tools#336).
    let flow_room = room::active().then(crate::combine::room::SchemaRoom::arm);
    let loaded = yaml::load(&text, engine.yaml_limits());
    if let Some(bytes) = flow_room.as_ref().and_then(|r| r.fault()) {
        return Err(HeaderFailure::OutOfMemory(format!(
            "memory ran out reserving room to read a header ({bytes} bytes) in the FHGM model \
             check; use a host with more memory"
        )));
    }
    drop(flow_room);
    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            if crate::diagnostics::entry(e.code).code.starts_with("LIMIT.") {
                return Err(HeaderFailure::Raise(FhgmError::Limit(Box::new(
                    Diagnostic::new(e.code, e.message),
                ))));
            }
            // Includes a non-string key, which PyYAML reads.
            let class = crate::header_report::pyyaml_class(e.code, &e.message);
            return Err(HeaderFailure::Yaml {
                message: e.message,
                exact: false,
                class,
            });
        }
    };
    if loaded.non_finite.is_some()
        || loaded
            .value
            .as_ref()
            .is_some_and(Value::has_python_number_difference)
    {
        PYTHON_NUMBER_READ.with(|read| read.set(true));
    }
    match loaded.value {
        Some(value @ Value::Object(_)) => Ok(value),
        _ => Err(HeaderFailure::NotObject),
    }
}

/// `parse_snapshot` for the carrier: framing and line decoding raise; a
/// YAML or non-object header is a B1 refusal.
pub(super) fn parse_snapshot(
    engine: &Engine,
    data: &[u8],
) -> Result<(Value, crate::checksum::Scan), Stop> {
    read_room(engine, data, "read the carrier's header")?;
    let (lines, scan) = frame(engine, data)?;
    match load_header(engine, &lines) {
        Ok(header) => Ok((header, scan)),
        Err(HeaderFailure::Raise(e)) => Err(Stop::Error(e)),
        Err(HeaderFailure::Yaml { message, exact, .. }) => Err(Stop::Refused(Refusal {
            rule: "B1",
            message: format!("the FHGFF3 header cannot be read: {message}"),
            exact,
            inventory: false,
        })),
        Err(HeaderFailure::NotObject) => Err(Stop::Refused(Refusal::new(
            "B1",
            "the FHGFF3 header metadata must be an object".into(),
        ))),
        Err(HeaderFailure::OutOfMemory(m)) => Err(Stop::OutOfMemory(m)),
    }
}

/// `released_verdict`: the header layer by shared header selection.
pub(super) fn released_verdict(engine: &Engine, header: &Value) -> Verdict {
    let Choice::Selected {
        header_type, file, ..
    } = engine.selector().select_record(header)
    else {
        return Verdict::Reject;
    };
    if header_type != "FHGFF3" {
        return Verdict::Reject;
    }
    match engine.schemas().compiled(&file) {
        Some((validator, _)) if validator.is_valid(&header.to_json()) => Verdict::Pass,
        _ => Verdict::Reject,
    }
}

/// The registered base row a citation selects (K1).
pub(super) fn base_for<'r>(entry: &'r Json, cited: Option<&Value>) -> Result<&'r Json, Stop> {
    let bases = entry
        .get("bases")
        .and_then(Json::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| {
            FhgmError::Lane(
                "schemas/bundled.json records no FHGM base registry, so the lane cannot say which released \
                 FHGFF3 bytes judge a carrier"
                    .into(),
            )
        })?;
    let Some(Value::String(cited)) = cited else {
        return Err(Stop::Refused(Refusal::new(
            "K1",
            "the carrier states no schema URL, so no FHGFF3 base release can be selected; a carrier must cite \
             the released fhgff3.json it follows"
                .into(),
        )));
    };
    let matches: Vec<&Json> = bases
        .iter()
        .filter(|row| {
            row.get("schemaUrls")
                .and_then(Json::as_array)
                .is_some_and(|urls| urls.iter().any(|u| u.as_str() == Some(cited.as_str())))
        })
        .collect();
    if matches.len() != 1 {
        let mut refs: Vec<String> = bases
            .iter()
            .map(|row| row.get("ref").map(text_of).unwrap_or_default())
            .collect();
        refs.sort();
        return Err(Stop::Refused(Refusal::new(
            "K1",
            format!(
                "the carrier cites schema {}, which no registered FHGFF3 base release answers to; the registered \
                 bases are {}",
                yaml::py_repr(cited),
                refs.join(", ")
            ),
        )));
    }
    Ok(matches[0])
}

/// The compiled base schema a registry row names, digest-checked.
fn base_validator<'e>(
    engine: &'e Engine,
    row: &Json,
) -> Result<(&'e Validator, &'e Json), FhgmError> {
    let file = row.get("file").and_then(Json::as_str).unwrap_or_default();
    let name = file.strip_prefix("schemas/").unwrap_or(file);
    let recorded = row
        .get("sha256")
        .map(text_of)
        .unwrap_or_else(|| "None".into());
    let bytes = fair_bioheaders_tools_bundles::schema(name).ok_or_else(|| {
        FhgmError::Lane(format!(
            "the FHGM base registry names {file}, which this build does not bundle"
        ))
    })?;
    let actual = hex_sha256(bytes);
    if actual != recorded {
        return Err(FhgmError::Lane(format!(
            "the bundled FHGFF3 base {file} has sha256 {actual}, not the {recorded} the FHGM base registry records \
             for {}: these are not the bytes that release names",
            row.get("ref").map(text_of).unwrap_or_else(|| "None".into())
        )));
    }
    engine.schemas().compiled(name).ok_or_else(|| {
        FhgmError::Engine(EngineError::Internal {
            message: format!("no compiled bundled schema {name}"),
        })
    })
}

fn first_error(
    validator: &Validator,
    root: &Json,
    instance: &Value,
) -> Option<(String, String, bool)> {
    schema::first_error_by_path_text(validator, root, instance)
}

/// [`first_error`], with room for the check reserved first (see [`room`]):
/// by the value's nodes and text, and more when it fails the schema. `what`
/// names the step in the out-of-memory message, built only when room is
/// armed. A value the validator accepts has no first error, so with room
/// armed it is validated once (a failing one twice: to know its room, then
/// for its errors); the result is the same either way.
fn checked_first_error(
    validator: &Validator,
    root: &Json,
    instance: &Value,
    what: &dyn Fn() -> String,
) -> Result<Option<(String, String, bool)>, Stop> {
    if room::active() {
        let what = what();
        room::reserve(|| room::check(instance, false), &what).map_err(Stop::OutOfMemory)?;
        if validator.is_valid(&instance.to_json()) {
            return Ok(None);
        }
        room::reserve(|| room::check(instance, true), &what).map_err(Stop::OutOfMemory)?;
    }
    Ok(first_error(validator, root, instance))
}

/// Room for reading a snapshot's header from its exact bytes (see
/// [`room`]).
fn read_room(engine: &Engine, data: &[u8], what: &str) -> Result<(), Stop> {
    room::reserve(|| engine.plain_header_room(Kind::Gff3, data), what).map_err(Stop::OutOfMemory)
}

/// Room for computing a snapshot's checksum (its checksum line read again)
/// and for the message that shows the stated one.
pub(super) fn checksum_room(scan: &crate::checksum::Scan, header: &Value) -> usize {
    let line = scan.checksum_line().map_or(0, |(line, _)| line.len());
    room::FIXED
        .saturating_add(line.saturating_mul(crate::combine::room::PER_METADATA_BYTE))
        .saturating_add(room::repr(header.get("checksum")).saturating_mul(3))
}

/// The records of `header`, for the room their checks and clones take.
fn models_of(header: &Value) -> &[Value] {
    match header.get(MODELS) {
        Some(Value::Array(models)) => models,
        _ => &[],
    }
}

/// A record's slot in an index by identity (a table grown by doubling holds
/// three times its size at once).
const INDEX_SLOT: usize = 3 * (std::mem::size_of::<(String, usize)>() + 1);

/// Room for [`carrier_models`] of `header`: each record cloned, with its
/// identity and that in the index.
fn models_room(header: &Value) -> usize {
    models_of(header).iter().fold(
        3 * std::mem::size_of::<(String, Value)>() * models_of(header).len(),
        |a, model| {
            a.saturating_add(room::clone(model))
                .saturating_add(2 * 64 + INDEX_SLOT)
                .saturating_add(room::text(model.get("modelId")).saturating_mul(2))
        },
    )
}

/// The text of a header's genome link (`assembly_keys`), at most.
fn link_room(header: &Value) -> usize {
    room::repr(header.get("genomeReference")).saturating_add(room::repr(header.get("derivedFrom")))
}

/// `SequenceScan.checksum()` over the framed bytes, once the header is read.
pub(super) fn file_checksum(
    engine: &Engine,
    scan: &crate::checksum::Scan,
    header: &Value,
) -> Result<String, String> {
    crate::header_report::scan_checksum(engine, scan, Kind::Gff3.prefix(), header)
}

/// The selected transport overlay and record contract.
#[derive(Clone, Copy)]
pub(super) struct Contracts<'a> {
    pub(super) transport: (&'a Validator, &'a Json),
    pub(super) record: (&'a Validator, &'a Json),
}

/// K1–K5 over one snapshot (`check_snapshot`); `checksum` is the digest
/// its bytes produce.
pub(super) fn check_snapshot(
    engine: &Engine,
    entry: &Json,
    data: &[u8],
    header: &Value,
    contracts: Contracts<'_>,
    checksum: &str,
    rules: &mut BTreeMap<String, RuleEvidence>,
) -> Result<(), Stop> {
    // The K1 and B1 messages show the cited schema and the stated checksum.
    room::reserve(
        || {
            room::FIXED.saturating_add(
                room::repr(header.get("schema"))
                    .saturating_add(room::repr(header.get("checksum")))
                    .saturating_mul(3),
            )
        },
        "select the base",
    )
    .map_err(Stop::OutOfMemory)?;
    let evidence = rules.contains_key("B1");
    let row = base_for(entry, header.get("schema")).map_err(|mut stop| {
        if let (true, Stop::Refused(refusal)) = (evidence, &mut stop) {
            refusal.rule = "B1";
        }
        stop
    })?;
    let (validator, root) = base_validator(engine, row)?;
    if let Some((path, message, exact)) = checked_first_error(validator, root, header, &|| {
        "check the header against its base".to_owned()
    })? {
        return Err(Stop::Refused(Refusal {
            rule: "B1",
            message: format!(
                "the carrier does not satisfy the released FHGFF3 base it cites ({}): {path}: {message}",
                row.get("ref").map(text_of).unwrap_or_default()
            ),
            exact,
            inventory: false,
        }));
    }
    let check_checksum = || {
        // The B1 boundary: no model verdict over bytes whose digest is stale.
        if header.get("checksum").and_then(Value::as_str) != Some(checksum) {
            return Err(Stop::Refused(Refusal::new(
                "B1",
                format!(
                    "File checksum mismatch: the header states {} and these bytes produce {}",
                    shown(header.get("checksum")),
                    yaml::py_repr(checksum)
                ),
            )));
        }
        Ok(())
    };
    if evidence {
        check_checksum()?;
        rules.insert(
            "B1".into(),
            RuleEvidence::pass("cited base and checksum verified"),
        );
    }
    if let Some((path, message, exact)) = checked_first_error(
        contracts.transport.0,
        contracts.transport.1,
        header,
        &|| "check the transport overlay".to_owned(),
    )? {
        return Err(Stop::Refused(Refusal {
            rule: "K1",
            message: format!(
                "the carrier does not satisfy the FHGM transport overlay: {path}: {message}"
            ),
            exact,
            inventory: false,
        }));
    }
    rules.insert("K1".into(), RuleEvidence::pass("transport evaluated"));
    if !evidence {
        check_checksum()?;
    }
    let models = match header.get(MODELS) {
        None => {
            return Err(Stop::Refused(Refusal::new(
                "K1",
                format!("the carrier carries no {MODELS} key, so there is no FHGM snapshot"),
            )));
        }
        Some(Value::Array(models)) => models,
        Some(_) => {
            return Err(Stop::Refused(Refusal::new(
                "K1",
                format!("{MODELS} must be an array of model records"),
            )));
        }
    };
    // Preserve the first failing rule while collecting independent evidence.
    // Engine errors always propagate, even after a predicate rejected.
    let mut first = None;
    let mut record = |key: &str, reason: &str, result: Result<(), Stop>| -> Result<(), Stop> {
        let outcome = match result {
            Ok(()) => RuleEvidence::pass(reason),
            Err(Stop::Refused(r)) if evidence => {
                let status = if r.inventory {
                    Verdict::NotRun
                } else {
                    Verdict::Reject
                };
                room::reserve(
                    || room::FIXED.saturating_add(r.message.len()),
                    "retain rule evidence",
                )
                .map_err(Stop::OutOfMemory)?;
                let outcome = RuleEvidence {
                    status,
                    reason: r.message.clone(),
                };
                if first
                    .as_ref()
                    .is_none_or(|old: &Refusal| old.inventory && !r.inventory)
                {
                    first = Some(r);
                }
                outcome
            }
            Err(stop) => return Err(stop),
        };
        rules.insert(key.into(), outcome);
        Ok(())
    };
    record(
        "K2",
        "all record shapes evaluated",
        (|| {
            for (position, model) in models.iter().enumerate() {
                if let Some((path, message, exact)) =
                    checked_first_error(contracts.record.0, contracts.record.1, model, &|| {
                        format!("check model record {position}")
                    })?
                {
                    return Err(Stop::Refused(Refusal {
                        rule: "K2",
                        message: format!(
                            "model record {position} is invalid under draft contract v0.1: {path}: {message}"
                        ),
                        exact,
                        inventory: false,
                    }));
                }
            }
            Ok(())
        })(),
    )?;
    // K3: each identity, its NFC key, its spellings and its index slot.
    room::reserve(
        || {
            models.iter().fold(room::FIXED, |a, model| {
                a.saturating_add(192 + INDEX_SLOT)
                    .saturating_add(room::text(model.get("modelId")).saturating_mul(6))
            })
        },
        "check the model identities",
    )
    .map_err(Stop::OutOfMemory)?;
    // A missing ID cannot hide duplicates among the other records or
    // produce a spurious duplicate "None". Only complete inputs earn a pass.
    let usable = |model: &Value, key: &str| {
        model
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
    };
    let identities = check_unique_ids(models.iter().filter(|m| usable(m, "modelId")));
    if identities.is_err() || models.iter().all(|m| usable(m, "modelId")) {
        record("K3", "all model identities evaluated", identities)?;
    }
    // K4 and K5: the inventory, the messages that show a record's
    // identity and target, and the genome links compared.
    room::reserve(
        || {
            let records = models.iter().fold(0usize, |a, model| {
                a.max(
                    room::text(model.get("modelId"))
                        .saturating_add(room::text(model.get("featureId")))
                        .saturating_mul(4)
                        .saturating_add(room::repr(model.get("reference")).saturating_mul(2)),
                )
            });
            room::FIXED
                .saturating_add(RowIndex::room(data))
                .saturating_add(records.saturating_mul(3))
                .saturating_add(link_room(header).saturating_mul(2))
        },
        "index the feature rows",
    )
    .map_err(Stop::OutOfMemory)?;
    if models.iter().any(|m| usable(m, "featureId")) {
        let targets = RowIndex::new(data).and_then(|inventory| {
            models
                .iter()
                .filter(|m| usable(m, "featureId"))
                .try_for_each(|m| {
                    if !evidence {
                        // Legacy reports marked Unicode table use even on successful
                        // K4 checks. Preserve that observable fallback signal without
                        // building diagnostic strings. K5 sees the same model IDs.
                        for key in ["modelId", "featureId"] {
                            if let Some(id) = m.get(key).and_then(Value::as_str) {
                                yaml::py_repr_len(id);
                            }
                        }
                    }
                    check_target(m, &inventory)
                })
        });
        if targets.is_err() || models.iter().all(|m| usable(m, "featureId")) {
            record("K4", "complete inventory evaluated", targets)?;
        }
    }
    let file_keys = assembly_keys(header);
    record(
        "K5",
        "all references compared",
        models
            .iter()
            .try_for_each(|m| check_reference(m, &file_keys)),
    )?;
    match first {
        Some(r) => Err(Stop::Refused(r)),
        None => Ok(()),
    }
}

/// `str(value)` of a decoded record or header value.
pub(super) fn py_str(value: Option<&Value>) -> String {
    crate::header_report::py_str(value)
}

/// K3 (deviation D4): one NFC-normalised `modelId` per snapshot. Groups are
/// visited in first-occurrence order, as the reference's dict is. NFC
/// follows current Unicode data (`unicode-normalization`), deliberately: a
/// reference on older `unicodedata` may keep apart a pair that newer
/// decompositions or combining classes make one ID.
fn check_unique_ids<'a>(models: impl Iterator<Item = &'a Value>) -> Result<(), Stop> {
    use std::collections::hash_map::Entry;
    use unicode_normalization::UnicodeNormalization;
    let mut seen: Vec<Vec<String>> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for model in models {
        let id = py_str(model.get("modelId"));
        match index.entry(id.nfc().collect()) {
            Entry::Occupied(at) => seen[*at.get()].push(id),
            Entry::Vacant(slot) => {
                slot.insert(seen.len());
                seen.push(vec![id]);
            }
        }
    }
    for ids in seen {
        if ids.len() > 1 {
            let mut spellings = ids.clone();
            spellings.sort();
            spellings.dedup();
            let detail = if spellings.len() > 1 {
                format!(
                    " ({} spellings equal under NFC normalisation)",
                    spellings.len()
                )
            } else {
                String::new()
            };
            return Err(Stop::Refused(Refusal::new(
                "K3",
                format!(
                    "Ambiguous model ID {}: {} records share it in one snapshot{detail}",
                    yaml::py_repr(&spellings[0]),
                    ids.len()
                ),
            )));
        }
    }
    Ok(())
}

fn unavailable(message: String) -> Stop {
    Stop::Refused(Refusal {
        rule: "K4",
        message,
        exact: true,
        inventory: true,
    })
}

/// `bytes.decode("utf-8", "backslashreplace")`.
fn backslash_replace(bytes: &[u8]) -> String {
    // Counted first, so the text is held in one buffer of its exact size
    // (an undecodable byte is four: `\xff`).
    let mut len = 0usize;
    utf8_pieces(bytes, |piece| {
        len = len.saturating_add(match piece {
            Ok(text) => text.len(),
            Err(_) => 4,
        });
    });
    let mut out = String::with_capacity(len);
    utf8_pieces(bytes, |piece| match piece {
        Ok(text) => out.push_str(text),
        Err(b) => {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            out.push_str("\\x");
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    });
    out
}

/// `bytes` as its valid UTF-8 runs (`Ok`) and its undecodable bytes, one
/// at a time (`Err`), in order: what `errors="backslashreplace"` sees.
fn utf8_pieces<'a>(bytes: &'a [u8], mut each: impl FnMut(Result<&'a str, u8>)) {
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                each(Ok(text));
                return;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                each(Ok(std::str::from_utf8(valid).expect("valid prefix")));
                let bad = e.error_len().unwrap_or(after.len());
                for &b in &after[..bad] {
                    each(Err(b));
                }
                rest = &after[bad..];
            }
        }
    }
}

/// `decode_row_id`: one raw `ID` value, percent-decoded over bytes and
/// checked as strict UTF-8; never a replacement character.
fn decode_row_id(value: &[u8]) -> Result<Vec<u8>, Stop> {
    // The refusal shows `repr(value.decode(errors="backslashreplace"))`. Row
    // data is not bounded by the header limits, so the shown text (up to
    // four bytes a byte) and the message (up to five) are each held in one
    // buffer of its exact size: [`RowIndex::room`] charges ten bytes a byte
    // of the longest ID.
    let refuse = |what: &str| {
        let shown = backslash_replace(value);
        let prefix = format!("a feature row declares a {what} percent escape in ID: ");
        let mut message = String::with_capacity(prefix.len() + yaml::py_repr_len(&shown));
        message.push_str(&prefix);
        yaml::push_py_repr(&mut message, &shown);
        unavailable(message)
    };
    // `%([0-9A-Fa-f]?)$`: a final `%` or `%` and one hex digit.
    let truncated = value.ends_with(b"%")
        || (value.len() >= 2
            && value[value.len() - 2] == b'%'
            && value[value.len() - 1].is_ascii_hexdigit());
    if truncated {
        return Err(refuse("truncated"));
    }
    let hex = |b: Option<&u8>| b.is_some_and(u8::is_ascii_hexdigit);
    let malformed = value
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'%' && !(hex(value.get(i + 1)) && hex(value.get(i + 2))));
    if malformed {
        return Err(refuse("malformed"));
    }
    let mut decoded = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        if value[i] == b'%' {
            let text = std::str::from_utf8(&value[i + 1..i + 3]).expect("hex digits");
            decoded.push(u8::from_str_radix(text, 16).expect("hex digits"));
            i += 3;
        } else {
            decoded.push(value[i]);
            i += 1;
        }
    }
    if let Err(e) = std::str::from_utf8(&decoded) {
        return Err(unavailable(format!(
            "a feature row ID percent-decodes to bytes that are not valid UTF-8 ({}): refusing to substitute a \
             replacement character into a model identity",
            crate::header_report::utf8_error_message(&decoded, e)
        )));
    }
    Ok(decoded)
}

/// `RowIndex`: every `ID` the feature rows declare, with its type and root
/// status. Malformed rows and identity attributes make it unavailable.
pub(super) struct RowIndex {
    rows: std::collections::HashMap<Vec<u8>, Vec<(Vec<u8>, bool)>>,
}

/// Python `bytes.strip()` white space.
fn py_byte_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn py_byte_strip(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|&b| !py_byte_space(b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|&b| !py_byte_space(b))
        .map_or(start, |e| e + 1);
    &bytes[start..end]
}

impl RowIndex {
    /// The room [`RowIndex::new`] takes (see [`room`]): its rows that
    /// declare an `ID`, counted by its line scan without allocating; the
    /// largest line's column table (collected before the line is judged);
    /// and the refusal that shows the longest `ID` (`decode_row_id`: its
    /// backslash-replaced text, up to four bytes a byte, and the message
    /// with its `repr`, up to five, each held at its exact size: ten bytes
    /// a byte). The index stops at the first line that is not nine columns.
    pub(super) fn room(data: &[u8]) -> usize {
        let mut rows = 0usize;
        let mut table = 0usize;
        let mut longest = 0usize;
        for line in data
            .split(|&b| b == b'\r' || b == b'\n')
            .filter(|l| !l.is_empty())
        {
            if line == b"##FASTA" {
                break;
            }
            if py_byte_strip(line).is_empty() || line.starts_with(b"#") {
                continue;
            }
            let columns = memchr::memchr_iter(b'\t', line).count() + 1;
            table = table.max(columns);
            if columns != 9 {
                break;
            }
            let mut fields = line.split(|&b| b == b'\t');
            let kind = fields.nth(2).unwrap_or_default();
            let attributes = fields.nth(5).unwrap_or_default();
            for attribute in attributes.split(|&b| b == b';') {
                if let Some(value) = attribute.strip_prefix(b"ID=") {
                    longest = longest.max(value.len());
                    rows = rows.saturating_add(room::PER_ROW).saturating_add(
                        (value.len() + kind.len()).saturating_mul(room::PER_ROW_TEXT_BYTE),
                    );
                }
            }
        }
        // Grown by doubling: its last block and the one before it, at once.
        let slots = table.checked_next_power_of_two().unwrap_or(usize::MAX);
        let table = slots.saturating_add(slots / 2);
        rows.saturating_add(table.saturating_mul(std::mem::size_of::<&[u8]>()))
            .saturating_add(longest.saturating_mul(10))
    }

    fn new(data: &[u8]) -> Result<RowIndex, Stop> {
        let mut rows: std::collections::HashMap<Vec<u8>, Vec<(Vec<u8>, bool)>> =
            std::collections::HashMap::new();
        // Physical lines, `[^\r\n]+`: CR, LF and CRLF alike, empty lines gone.
        for line in data
            .split(|&b| b == b'\r' || b == b'\n')
            .filter(|l| !l.is_empty())
        {
            if line == b"##FASTA" {
                break;
            }
            if py_byte_strip(line).is_empty() || line.starts_with(b"#") {
                continue;
            }
            let columns: Vec<&[u8]> = line.split(|&b| b == b'\t').collect();
            if columns.len() != 9 {
                return Err(unavailable(
                    "expected nine columns in each GFF3 feature row".into(),
                ));
            }
            let mut declared: Vec<Vec<u8>> = Vec::new();
            let mut has_parent = false;
            for attribute in columns[8].split(|&b| b == b';') {
                let (key, value, separator) = match attribute.iter().position(|&b| b == b'=') {
                    Some(at) => (&attribute[..at], &attribute[at + 1..], true),
                    None => (attribute, &attribute[attribute.len()..], false),
                };
                let stripped = py_byte_strip(key);
                if key != stripped && (stripped == b"ID" || stripped == b"Parent") {
                    return Err(unavailable(
                        "untrustworthy feature inventory: whitespace in ID/Parent tag".into(),
                    ));
                }
                if key == b"ID" {
                    if !separator
                        || value.is_empty()
                        || !declared.is_empty()
                        || value.contains(&b',')
                    {
                        return Err(unavailable(
                            "untrustworthy feature inventory: malformed or duplicate ID attribute"
                                .into(),
                        ));
                    }
                    declared.push(decode_row_id(value)?);
                } else if key == b"Parent" {
                    // A bare or empty Parent is present and cannot establish a root.
                    has_parent = true;
                }
            }
            for identifier in declared {
                rows.entry(identifier)
                    .or_default()
                    .push((columns[2].to_vec(), has_parent));
            }
        }
        Ok(RowIndex { rows })
    }
}

/// K4: `featureId` resolves to exactly one local root gene row.
fn check_target(model: &Value, rows: &RowIndex) -> Result<(), Stop> {
    let feature_id = py_str(model.get("featureId"));
    let found = rows
        .rows
        .get(feature_id.as_bytes())
        .map(Vec::as_slice)
        .unwrap_or_default();
    // Rendering a diagnostic can set the unicode-repr divergence marker.
    // Only inspect the display form if we actually need that diagnostic.
    let suffix = match found {
        [(kind, has_parent)] if kind == b"gene" || kind == b"SO:0000704" => {
            if !has_parent {
                return Ok(());
            }
            " has a Parent attribute, so it is not a root gene row"
        }
        _ => "",
    };
    let model_id = yaml::py_repr(&py_str(model.get("modelId")));
    let shown_feature = yaml::py_repr(&feature_id);
    Err(Stop::Refused(Refusal::new(
        "K4",
        format!("Model {model_id} must target one local gene row: {shown_feature}{suffix}"),
    )))
}

type LinkKeys = BTreeMap<&'static str, String>;

/// `assembly_keys`: the file's genome link as comparable keys.
fn assembly_keys(header: &Value) -> LinkKeys {
    let mut keys = LinkKeys::new();
    if let Some(reference @ Value::Object(_)) = header.get("genomeReference") {
        keys.insert("accession", py_str(reference.get("accession")));
        keys.insert("seqcol_id", py_str(reference.get("seqcol_id")));
    }
    // `header.get("derivedFrom") or []`: only a list's object items count
    // (iterating an object yields its keys, which are never objects).
    if let Some(Value::Array(parents)) = header.get("derivedFrom") {
        for parent in parents {
            if matches!(parent, Value::Object(_))
                && parent.get("headerType").and_then(Value::as_str) == Some("FHR")
                && parent.get("relationship").and_then(Value::as_str) == Some("annotates")
            {
                keys.insert("fhr_checksum", py_str(parent.get("checksum")));
            }
        }
    }
    keys
}

/// `reference_keys`: one record's own reference as comparable keys.
fn reference_keys(model: &Value) -> LinkKeys {
    let mut keys = LinkKeys::new();
    let Some(reference @ Value::Object(_)) = model.get("reference") else {
        return keys;
    };
    if let Some(genome @ Value::Object(_)) = reference.get("genomeReference") {
        keys.insert("accession", py_str(genome.get("accession")));
        keys.insert("seqcol_id", py_str(genome.get("seqcol_id")));
    }
    if let Some(annotates) = reference.get("annotates") {
        keys.insert("fhr_checksum", py_str(Some(annotates)));
    }
    keys
}

fn links_conflict(left: &LinkKeys, right: &LinkKeys) -> bool {
    left.iter()
        .any(|(k, v)| right.get(k).is_some_and(|w| w != v))
}

fn links_match(left: &LinkKeys, right: &LinkKeys) -> bool {
    left.keys().any(|k| right.contains_key(k)) && !links_conflict(left, right)
}

/// K5: comparable with, and never contradicting, the file genome link.
fn check_reference(model: &Value, file_keys: &LinkKeys) -> Result<(), Stop> {
    let keys = reference_keys(model);
    let detail = if links_conflict(&keys, file_keys) {
        "carries a reference that contradicts the file genome link"
    } else if !links_match(&keys, file_keys) {
        "has no reference form comparable with the file genome link"
    } else {
        return Ok(());
    };
    let model_id = yaml::py_repr(&py_str(model.get("modelId")));
    Err(Stop::Refused(Refusal::new(
        "K5",
        format!("Model {model_id} {detail}"),
    )))
}

/// A snapshot that passed K1–K5 (the reference's `Snapshot`).
pub(super) struct Snapshot {
    pub(super) checksum: String,
    pub(super) header: Value,
    /// `{str(modelId): model}` in first-occurrence order (K3 made the IDs
    /// unique).
    pub(super) models: Vec<(String, Value)>,
}

impl Snapshot {
    fn model(&self, id: &str) -> Option<&Value> {
        self.models.iter().find(|(k, _)| k == id).map(|(_, v)| v)
    }
}

pub(super) fn carrier_models(header: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    if let Some(Value::Array(models)) = header.get(MODELS) {
        for model in models {
            let id = py_str(model.get("modelId"));
            match index.get(&id) {
                Some(&at) => out[at].1 = model.clone(),
                None => {
                    index.insert(id.clone(), out.len());
                    out.push((id, model.clone()));
                }
            }
        }
    }
    out
}

/// One supplied predecessor through K1–K5, in the reference's order: its
/// checksum first (`SequenceScan.checksum`, which reads the header and
/// raises what it meets; a PyYAML error the engine's reader cannot classify
/// is the base `YAMLError`), then the snapshot.
pub(super) fn check_prior(
    engine: &Engine,
    entry: &Json,
    data: &[u8],
    contracts: Contracts<'_>,
    rules: &mut BTreeMap<String, RuleEvidence>,
    marks: &mut Vec<&'static str>,
) -> Result<Snapshot, Stop> {
    let raise = |message: String| {
        Stop::Error(FhgmError::Raised {
            python_type: "ValueError".into(),
            message,
            message_exact: true,
            divergences: Vec::new(),
        })
    };
    read_room(engine, data, "read a predecessor's header")?;
    let (lines, scan) = frame(engine, data)?;
    if scan.candidate_count() != 1 {
        return Err(raise(
            "Expected exactly one scalar checksum header line".into(),
        ));
    }
    let header = match load_header(engine, &lines) {
        Ok(header) => header,
        Err(HeaderFailure::Raise(e)) => return Err(Stop::Error(e)),
        Err(HeaderFailure::Yaml {
            message,
            exact,
            class,
        }) => {
            return Err(Stop::Error(FhgmError::Raised {
                python_type: class.into(),
                message,
                message_exact: exact,
                divergences: Vec::new(),
            }));
        }
        Err(HeaderFailure::NotObject) => return Err(raise(INCOMPLETE_CHECKSUM_LINE.into())),
        Err(HeaderFailure::OutOfMemory(m)) => return Err(Stop::OutOfMemory(m)),
    };
    mark_divergences(&header, marks);
    room::reserve(
        || checksum_room(&scan, &header),
        "compute a predecessor's checksum",
    )
    .map_err(Stop::OutOfMemory)?;
    let checksum = file_checksum(engine, &scan, &header).map_err(raise)?;
    check_snapshot(engine, entry, data, &header, contracts, &checksum, rules)?;
    // The snapshot kept as history: its records cloned.
    room::reserve(
        || room::FIXED.saturating_add(models_room(&header)),
        "keep a predecessor",
    )
    .map_err(Stop::OutOfMemory)?;
    Ok(Snapshot {
        checksum: py_str(header.get("checksum")),
        models: carrier_models(&header),
        header,
    })
}

const INCOMPLETE_CHECKSUM_LINE: &str =
    "The checksum header line must contain the complete checksum value as a single-line scalar";

fn first_chars(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// Python `==` between two decoded values (K6 compares strings K2 checked).
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    a == b
}

/// Room for K6 over the carrier (see [`room`]): the carrier kept as a
/// snapshot (its header and records cloned, and its records again for the
/// report), and per revision pointer its verdict, whose detail shows a
/// pointer's identity and versions, and the transient message and genome
/// links of one comparison.
pub(super) fn pointer_room(header: &Value, history: &[(String, Snapshot)]) -> usize {
    let models = models_of(header);
    let versions = history
        .iter()
        .flat_map(|(_, s)| s.models.iter().map(|(_, m)| m))
        .chain(models)
        .fold(0usize, |a, m| a.max(room::repr(m.get("modelVersion"))));
    let links = history
        .iter()
        .fold(link_room(header), |a, (_, s)| a.max(link_room(&s.header)));
    let references = history
        .iter()
        .flat_map(|(_, s)| s.models.iter().map(|(_, m)| m))
        .chain(models)
        .fold(0usize, |a, m| a.max(room::repr(m.get("reference"))));
    let mut pointers = 0usize;
    let mut largest = 0usize;
    for model in models.iter().filter(|m| m.get("predecessor").is_some()) {
        let one = room::text(model.get("modelId"))
            .saturating_mul(8)
            .saturating_add(room::repr(model.get("predecessor")).saturating_mul(2))
            .saturating_add(versions.saturating_mul(2))
            .saturating_add(1024);
        largest = largest.max(one);
        pointers = pointers
            .saturating_add(3 * std::mem::size_of::<Pointer>())
            .saturating_add(one);
    }
    room::FIXED
        .saturating_add(room::clone(header))
        .saturating_add(models_room(header).saturating_mul(2))
        .saturating_add(pointers)
        .saturating_add(largest.saturating_mul(3))
        .saturating_add(links.saturating_add(references).saturating_mul(4))
}

/// `resolve_predecessor`: `(resolvable, detail)` for one revision pointer,
/// against the supplied history only.
pub(super) fn resolve_predecessor(
    model_id: &str,
    model: &Value,
    carrier: &Snapshot,
    history: &[(String, Snapshot)],
) -> (bool, String) {
    let unresolvable = |detail: String| (false, detail);
    let pointer = model.get("predecessor");
    let field = |key: &str| pointer.and_then(|p| p.get(key));
    let snapshot = py_str(field("annotationChecksum"));
    let prior = history.iter().find(|(k, _)| *k == snapshot).map(|(_, s)| s);
    let Some(prior) = prior.filter(|_| snapshot != carrier.checksum) else {
        return unresolvable(
            "the predecessor snapshot is the current file or was not supplied".into(),
        );
    };
    let named = py_str(field("modelId"));
    if named != model_id {
        return unresolvable(format!(
            "the pointer names another model ID {}",
            yaml::py_repr(&named)
        ));
    }
    let Some(prior_model) = prior.model(model_id) else {
        return unresolvable(format!(
            "the predecessor snapshot has no model {}",
            yaml::py_repr(model_id)
        ));
    };
    let repr = |v: Option<&Value>| shown(v);
    if !same(prior_model.get("modelVersion"), field("modelVersion")) {
        return unresolvable(format!(
            "the predecessor records version {}, not {}",
            repr(prior_model.get("modelVersion")),
            repr(field("modelVersion"))
        ));
    }
    if same(prior_model.get("modelVersion"), model.get("modelVersion")) {
        return unresolvable("the revision reuses the predecessor model version".into());
    }
    for (other_checksum, other) in history {
        if *other_checksum == snapshot {
            continue;
        }
        let Some(other_model) = other.model(model_id) else {
            continue;
        };
        let Some(other_pointer @ Value::Object(items)) = other_model.get("predecessor") else {
            continue;
        };
        if !items.is_empty()
            && other_pointer
                .get("annotationChecksum")
                .and_then(Value::as_str)
                == Some(snapshot.as_str())
            && other_pointer.get("modelId").and_then(Value::as_str) == Some(model_id)
            && same(other_pointer.get("modelVersion"), field("modelVersion"))
            && !same(
                other_model.get("modelVersion"),
                prior_model.get("modelVersion"),
            )
            && links_match(&assembly_keys(&other.header), &assembly_keys(&prior.header))
            && links_match(&reference_keys(other_model), &reference_keys(prior_model))
        {
            return unresolvable(format!(
                "the pointed record already has a recorded successor in supplied snapshot {}...",
                first_chars(other_checksum, 8)
            ));
        }
    }
    if !links_match(
        &assembly_keys(&carrier.header),
        &assembly_keys(&prior.header),
    ) {
        return unresolvable("no matching assembly link with the predecessor snapshot".into());
    }
    if !links_match(&reference_keys(model), &reference_keys(prior_model)) {
        return unresolvable("no matching record reference with the predecessor record".into());
    }
    (
        true,
        format!(
            "predecessor {}... version {}",
            first_chars(&snapshot, 8),
            repr(field("modelVersion"))
        ),
    )
}
