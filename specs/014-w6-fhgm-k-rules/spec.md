# Feature Specification: W6 slice C — FHGM model checks (engine)

**Feature Branch**: `p14-w6c-fhgm` (part 1)

**Created**: 2026-12-03

**Status**: Draft

**Input**: "W6 slice C (Tools#214, inventory row 18): port the FHGM native model checks (K-rules) of Tools-Python `bioheaders/fhgm.py`, opt-in with `BIOHEADERS_EXPERIMENTAL_FHGM=1`, to the Rust engine, with parity against Tools-Python. Engine only: no C ABI, PyO3, `TOOLKIT_ABI_TRANSITION` or engine-python.yml change. Split into focused PRs: (1) the registry/contract loading and the first K-rule family, (2) the remaining K-rules, (3) K6 history."

**Sources**: Tools #205 inventory (comment 7263817282, row 18); Tools #214 (the W6 status note 7364484707 and the slice C claim 7366627353); Tools-Python `bioheaders/fhgm.py`, `schema_validator.py`, `schemas/bundled.json` (`modelContracts.FHGM`, `drafts.FHGM`) and `tests/fhgm_*` at `3380f95` (identical to this repository's mirror); `docs/FHGM-MODEL.md`; FHGM-Specification `development/conformance` at the pinned suite revision `d9d131a` (manifest, `run_conformance.py`, `base_matrix.json`); FAIR-bioHeaders-Specification v0.8.0 `model-contracts/fhgm/0.1`.

## Clarifications

### Session 2026-12-03

Answered from the tasking, the reference and the W6 status note, without asking the user, as the tasking directs.

- Q: How is the opt-in expressed, given that the engine reads no environment? → A: As explicit options. `FhgmOptions { enabled, contract }` is passed per call. `gate_value_enabled(value)` and `FhgmContract::from_selection(value)` read the two variables' values as the reference does (the shared lane vocabulary; `draft`, empty, `0.1` or a refusal). A binding passes the values through, and a closed gate refuses with the reference's text.
- Q: Where do the contract bytes and registry live? → A: In the bundles crate, apart from `bundle.json`. The bytes are the three pinned FHGM files, and the registry is the toolkit's `modelContracts.FHGM` and `drafts.FHGM` rows, verbatim. FHGM is not a header schema, and adding it to `bundle.json` would change the bundle id that provenance reports. A test checks the rows and bytes against the in-repository toolkit bundle.
- Q: What is in part 1? → A: The contracts and registry, contract selection, the layered report, B1 (header read, cited base schema, checksum boundary), K1 (base selection and transport overlay) and K2 (whole-record contract). A carrier that passes K2 reports the model `not-run` under K3 with a fixed reason until parts 2 (K3–K5) and 3 (K6 history) land. This engine therefore never reports a model `pass`.
- Q: Which `format: uri` rule? → A: The reference environment's. Tools-Python installs `jsonschema[format]`, so `rfc3987` is present and `format: uri` is `rfc3987.parse(value, rule="URI")`: RFC 3986 `URI`, ASCII only, with Python's `$` admitting one final line feed. The engine implements that grammar for the FHGM contracts only. Header schemas keep the engine's existing format rules (decision 9).
- Q: Which `pattern` engine? → A: ECMA-262, as for every contract in the engine (decision 9). Where Python's `\s` differs (U+001C–U+001F, U+FEFF), the record is rejected under K2 either way, and the differing messages are pinned by name.
- Q: What input does the engine take? → A: The carrier's exact bytes, as the reference library receives them. Gzip bytes have no readable header here, as in the reference, and the CLI decompresses before calling the library.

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

- **SC-001**: All 1,613 entries accounted for: 860 exact, 723 unported, 10 inexact PyYAML texts (5 mutations under 2 selections), and 20 pinned divergences.
- **SC-002**: CI green. Independent review by a different model before Adam merges.
