# Feature Specification: W6 slice C — FHGM model checks (engine)

**Feature Branch**: `p14-w6c-fhgm` (part 1, #270), `p14-w6c-fhgm-k3k5` (part 2, #275), `p14-w6c-fhgm-k6` (part 3)

**Created**: 2026-12-03

**Status**: Draft

**Input**: "W6 slice C (Tools#214, inventory row 18): port the FHGM native model checks (K-rules) of Tools-Python `bioheaders/fhgm.py`, opt-in with `BIOHEADERS_EXPERIMENTAL_FHGM=1`, to the Rust engine, with parity against Tools-Python. Engine only: no C ABI, PyO3, `TOOLKIT_ABI_TRANSITION` or engine-python.yml change. Split into focused PRs: (1) the registry/contract loading and the first K-rule family, (2) the remaining K-rules, (3) K6 history."

**Sources**: Tools #205 inventory (comment 7263817282, row 18); Tools #214 (the W6 status note 7364484707 and the slice C claim 7366627353); Tools-Python `bioheaders/fhgm.py`, `schema_validator.py`, `schemas/bundled.json` (`modelContracts.FHGM`, `drafts.FHGM`) and `tests/fhgm_*` at `3380f95` (identical to this repository's mirror); `docs/FHGM-MODEL.md`; FHGM-Specification `development/conformance` at the pinned suite revision `d9d131a` (manifest, `run_conformance.py`, `base_matrix.json`); FAIR-bioHeaders-Specification v0.8.0 `model-contracts/fhgm/0.1`.

## Clarifications

### Session 2026-12-03 (part 1; history, superseded where later sessions say so)

Answered from the tasking, the reference and the W6 status note, without asking the user, as the tasking directs.

- Q: How is the opt-in expressed, given that the engine reads no environment? → A: As explicit options. `FhgmOptions { enabled, contract }` is passed per call. `gate_value_enabled(value)` and `FhgmContract::from_selection(value)` read the two variables' values as the reference does (the shared lane vocabulary; `draft`, empty, `0.1` or a refusal). A binding passes the values through, and a closed gate refuses with the reference's text.
- Q: Where do the contract bytes and registry live? → A: In the bundles crate, apart from `bundle.json`. The bytes are the three pinned FHGM files, and the registry is the toolkit's `modelContracts.FHGM` and `drafts.FHGM` rows, verbatim. FHGM is not a header schema, and adding it to `bundle.json` would change the bundle id that provenance reports. A test checks the rows and bytes against the in-repository toolkit bundle.
- Q: What is in part 1? → A: The contracts and registry, contract selection, the layered report, B1 (header read, cited base schema, checksum boundary), K1 (base selection and transport overlay) and K2 (whole-record contract). A carrier that passes K2 reports the model `not-run` under K3 with a fixed reason until parts 2 (K3–K5) and 3 (K6 history) land. This engine therefore never reports a model `pass`.
- Q: Which `format: uri` rule? → A: The reference environment's. Tools-Python installs `jsonschema[format]`, so `rfc3987` is present and `format: uri` is `rfc3987.parse(value, rule="URI")`: RFC 3986 `URI`, ASCII only, with Python's `$` admitting one final line feed. The engine implements that grammar for the FHGM contracts only. Header schemas keep the engine's existing format rules (decision 9).
- Q: Which `pattern` engine? → A: ECMA-262, as for every contract in the engine (decision 9). Python's `\s` has U+0085 and U+001C–U+001F, and ECMA's has U+FEFF instead. In a K2 text field the record is rejected under K2 either way, and only the message differs. In an accession's `^\S+$`, the verdict changes. That pattern appears in the base schema's `genomeReference` (checked at B1, and by the header layer) and in the record's (K2). For U+0085 or U+001C–U+001F, the reference rejects and the engine passes that rule. For U+FEFF, the reference passes (a model `pass` when header and record agree) and the engine rejects. Decision 9 stands, and every such entry is pinned by name.
- Q: What about non-string YAML keys and U+FEFF in header values? → A: The engine keeps its W0 reader. That reader refuses a non-string key at any depth, under B1 ("Metadata object keys must be strings"; at the top level, "FHR metadata must be an object with string keys"). PyYAML reads such keys. The reference then raises `TypeError` for a top-level key, and judges a nested one as data: an `x-` value passes, and inside a record or `genomeReference` it is a K2 `additionalProperties` reject. Whether to align nested keys with PyYAML is raised on #214 as a decision for David. A plain-scalar U+FEFF in a header value is refused (B1), per the U+FEFF ruling (#214 comment 7358197481: YAML 1.2 behaviour, quoted forms allowed, never stripped). Quoted forms match the reference.
- Q: Is there an analogue of `BIOHEADERS_FHGM_MAX_BYTES`? → A: No. The reference bounds the bytes its CLI retains with that variable, and a malformed value raises `FHGMLaneError` when the gate opens. The engine reads no environment and is handed the bytes, so the bound belongs to a caller, and that refusal has no engine analogue. Engine header limits apply as everywhere (`FhgmError::Limit`).
- Q: What input does the engine take? → A: The carrier's exact bytes, as the reference library receives them. Gzip bytes have no readable header here, as in the reference, and the CLI decompresses before calling the library.

### Session 2026-12-03 (part 2: K3–K5)

- Q: Where does NFC come from? → A: From `unicode-normalization`, with `tinyvec`, as a normal caret requirement (0.1.26, Unicode 18.0). Adam approved it as a routine dependency, and it passes cargo deny at MSRV 1.85.
- Q: Should NFC match the reference's Unicode version? → A: No. **K3 follows current Unicode data**, by Adam's decision on #275.
  - **Why:** K3 only flags ambiguous hand-written model IDs, and nothing generated depends on NFC. The Python reference's version is its interpreter's (Unicode 13–16 across Python 3.10–3.14). Rust is becoming the reference, and there are essentially no users to keep compatible.
  - **The consequence:** the engine differs from a reference on older `unicodedata` for code points whose NFD mapping or canonical combining class changed. Against 15.1, which this manifest records as `reference.unicodedata`, that is 20 NFD and 80 combining-class code points. K3 can therefore reject a pair the reference keeps apart.
  - **The pins:** the manifest pins three decomposition pairs and three combining-class reorderings (U+1AD0, U+0897, U+10ECB) as `NewerUnicode`. Each pin names both spellings and requires exactly the K3 rejection.
  - **The test:** `k3_combining_class_reordering` checks that reordering agrees where both versions know the marks.
- Q: A lone surrogate in `featureId`? → A: PyYAML decodes `"t\ud800"`, and the reference rejects under K4 ("not encodable as UTF-8"). The W0 reader refuses the escape while reading the header (B1), so this is pinned by name with the other W0 reader items on #214.
- Q: How is K4's inventory read? → A: As the reference's `RowIndex`:
  - **Lines:** physical lines over the whole carrier (`[^\r\n]+`), ending at `##FASTA`.
  - **Skipped:** blank and `#` lines.
  - **Rows:** nine tab-separated columns.
  - **`ID`:** one per row, with no comma. It is strictly percent-decoded (a truncated or malformed escape refuses), and the decoded bytes must be strict UTF-8.
  - **`Parent`:** a bare or empty `Parent` still makes the row a non-root.

  An untrustworthy inventory leaves K4 `not-run` with the reference's reason. The record's `featureId` is compared byte-for-byte as UTF-8.
- Q: K5? → A: As the reference's `assembly_keys`/`reference_keys`. Values are compared as Python `str()` forms, so a shared key that differs contradicts, and no shared key is incomparable.
- Q: What remains? → A: K6 and predecessor history (part 3). A carrier that passes K5 reports `not-run` under K6.

### Session 2026-12-03 (part 3: K6 history)

- Q: In what order are predecessors read? → A: In the reference's order. Each one's checksum comes first (`cli.checksum`, i.e. `SequenceScan.checksum`):
  - Framing errors, a checksum line count other than one, header-line decoding errors and PyYAML errors are raised.
  - A non-mapping header raises the incomplete-checksum-line `ValueError`.
  - Types and texts match the reference, with one looseness: a PyYAML error whose text is the engine reader's own is raised as the base `YAMLError` when the engine's failure doesn't identify the subclass. That is about half of them, and it is checked by `yaml_class`.

  Then the snapshot goes through K1–K5, including the stale-digest B1 check (the stated checksum must equal the one its bytes produce). Bytes are framed without decompression, as the reference's library reads them.
- Q: What does a failed predecessor do? → A: It leaves the carrier's model `not-run` under the failing rule. The rule's evidence goes to that snapshot's `snapshots[-1].rules` (`reject`, or `not-run` for an unavailable inventory). The carrier's own K1–K5 evidence stays `pass`.
- Q: How is history keyed? → A: As the reference's dict: by the snapshot's stated checksum. A repeated checksum keeps its first position and takes the later snapshot.
- Q: When is a model `pass` reported? → A: Only when the carrier and every supplied snapshot pass K1–K5 and every pointer is resolvable. `engine_passes_only_where_the_reference_passes` asserts that every engine `pass` in the manifest is a reference `pass` with every layer equal, except the 12 entries named in `ALLOWED_EXTRA_PASSES`. Those are decision 9 accepting an accession with U+0085, U+001C or U+001F, carried by the header and record of the carrier (6) or of a predecessor linked by an FHR annotates checksum (6). The reference rejects that file at B1, giving `reject` for a carrier and `not-run` for a predecessor.
- Q: Which other predecessor-position differences are pinned (review of #278)? → A: Each is pinned by name with a strict check of the engine's outcome:
  - a decision-9 accession in a predecessor beside a normal carrier (engine: K6 reject, no matching assembly link; reference: `not-run` B1);
  - a U+FEFF accession in a predecessor (engine: `not-run` B1; reference: `pass` or K6 reject);
  - a predecessor with a nested non-string key, a lone-surrogate escape or a plain-scalar U+FEFF value (engine: the W0 reader's YAML error is raised; reference: `pass`);
  - newer-Unicode model IDs in a predecessor (engine: `not-run` K3; reference: `pass`).

### Limits of this slice's evidence

- K3–K6 and predecessor reading are not ported. Entries the reference carries past K2 are compared on every ported layer (header, checksum, base, record count, K1/K2 evidence) and counted.
- A header over an engine limit (header bytes or lines, YAML nodes or depth) is `FhgmError::Limit`. The reference has no limit, and no manifest entry reaches one.
- PyYAML error text is the engine reader's own, as in W3. Those B1 refusals are pinned by mutation.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - FHGM model checks from the engine (Priority: P1)

A caller that has opted in to FHGM gets the reference's layered report for a carrier.

**Independent Test**: The parity manifest. Every entry the reference ends at B1, K1 or K2, or where it raises, is equal in every layer, rule, reason, base, record count, rule evidence and report text. Entries the reference carries past K2 are equal on every ported layer.

**Acceptance Scenarios**:

1. **Given** a closed gate or an unknown contract selection, **Then** the reference's `FHGMLaneError` text.
2. **Given** an unreadable or non-object header, a stale checksum, a base-schema failure, an unregistered citation, a transport failure or an invalid record, **Then** a `reject` under B1, K1 or K2 with the reference's reason, and the base and record count the reference reports.
3. **Given** a framing or header-line decoding failure, **Then** the reference's `ValueError` or `UnicodeDecodeError`.
4. **Given** a carrier that passes K2, **Then** `not-run` under K3 with the fixed reason, and the same header, checksum, base, record count and K1/K2 evidence as the reference.

## Requirements *(mandatory)*

- **FR-001**: `Engine::fhgm_check_models` ports `check_models` through K2, never panicking. The selection and gate helpers read values as the reference does.
- **FR-002**: The pinned bytes and registry rows are the toolkit's, digest-checked by a test and at use.
- **FR-003**: A parity manifest generated from Tools-Python main, committed as data. It has an exact entry count, tamper and mutation guards, the reference and suite commits pinned, the unported and inexact-YAML counts pinned, and every divergence pinned by name and shape.
- **FR-004**: No new dependency, no C ABI or PyO3 change, MSRV 1.85.

## Success Criteria *(mandatory)*

- **SC-001** (part 1): all 1,657 entries accounted for: 860 exact, 729 unported, 10 inexact PyYAML texts (5 mutations under 2 selections) and 58 pinned divergences. Part 2: 1,675 entries, with 1,090 exact, 503 unported, 10 inexact and 72 divergences. Part 3: 1,727 entries, with 1,617 exact, 0 unported, 14 inexact and 96 divergences.
- **SC-002**: CI green. Independent review by a different model before Adam merges (Claude Sonnet 5.5: approve with fixes; all six findings fixed).
