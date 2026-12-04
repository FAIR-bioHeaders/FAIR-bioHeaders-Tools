# Tasks: W6 exports (ABI 0.5) and Tools-Python routing

**Input**: `specs/015-w6-abi-exports/` (spec, plan, research)

## Phase 1: Setup

- [x] T001 Claim on #214 (7398622332).
- [x] T002 Post the export shape on #214 (7398729540).

## Phase 2: PR 1, Tools ABI 0.5 (US1–US3)

- [x] T003 `FhgmReport::divergences`, with its detectors (research R3). `fhgm_parity.rs` checks that every pinned divergence is marked and counts the exact entries the conservative marks also catch (142; 64 without `unicode-repr`).
- [x] T004 `Engine::read_document_value`. `ABI_VERSION` (0, 5).
- [x] T005 C ABI: `fh_seqcol_*`, `fh_genome_reference_*` and `fh_fhgm_*`. Header regenerated, README.
- [x] T006 `tests/w6_abi.rs`: Rust and C projections are equal for every entry of the three manifests, plus argument, NULL and handle cases.
- [x] T007 PyO3 and shim: `Engine.seqcol`, `Engine.genome_reference_result`, `Engine.fhgm_check_models` and their result classes. `tests/test_w6.py` is exhaustive over the manifests.
- [x] T008 Raise the old ABI assertions to 0.5, set `TOOLKIT_ABI_TRANSITION: '0.5'`, CHANGELOG. Then fmt, clippy, tests, the PR, green CI and a report.
- [x] T008a Independent review (Claude Fable 5.2, 8 findings), all fixed:
  1. The FHGM list accessors are written out, so they have prototypes. `header_exports.rs` checks the exports against the header, and `smoke.c` calls them.
  2. `ecma-line-terminator` mark.
  3. Raises carry the marks and are inexact.
  4. `unicode-repr` and `PY_UNICODE_VERSION`.
  5. 24 manifest entries pinned, and spec.md corrected.
  6. `enabled` must be a bool.
  7. SeqCol `OSError` subclasses; D-08 reference limits as a status.
  8. Docs, and real BGZF in the parity tests.

- [x] T008b W6 follow-up from the independent review of Tools-Python #30 (Claude Fable 5.2), still within ABI 0.5:
  1. A `python-number` mark, with 128 FHGM manifest entries (42 pinned `PythonNumber`).
  2. Python's integer limit in the FHR reader (D-08, the GFF3 header report), with 26 D-08 entries and the recorded `_parent` reads.
  3. `ParentRow::reference` in C (`fh_parentlinks_parent_reference*`) and Python (`ParentRow.reference`).
  4. `fhgm_bundle_json` / `fh_fhgm_bundle` / `fhgm_bundle`.
- [x] T008c Independent review of #280 (Claude Fable 5.2, 7 findings), all fixed:
  1. The YAML reader re-reads flow collections with a port of PyYAML's flow scanner and parser (`yaml_flow.rs`), so it refuses what PyYAML refuses: long simple keys, `|`/`>` entries, `?` in an entry, empty keys. It also refuses flow values PyYAML reads differently. Cases go in the D-08, FHGM and header-report manifests. A flow differential against PyYAML (about 57,000 mutations) shows 0 mismatches.
  2. The GFF3 header report marks `schema` inexact on `python-number`. `verify` and `validate` were checked end to end.
  3. Key errors follow the reference's order: root keys before nested ones.
  4. Duplicate non-string keys are compared as Python dict keys.
  5. An integer over Python's limit on `verify`, `verify-links` or `validate`: Tools-Python #30 falls back to the Python path. The engine's general reader keeps exact integers of any length, as `test_api.py` requires.
  6. Docs: an inexact reference view can differ in status.
  7. Tools-Python #30 detects features (`fhgm_bundle`, `ParentRow.reference`) as well as pinning the commit.
- [x] T008d Second independent review of #280 (Claude Fable 5.2, 4 findings), all fixed:
  1. The duplicate-key check uses a hash set of Python dict-key forms, built once per key with the cheap `Number::to_f64`. It was quadratic. A timing-bounded unit test covers 5,000 float keys and 20,000 string keys.
  2. An empty block key after `- `, `? ` or `: ` is PyYAML's ParserError. Block cases are in all three manifests, and a block-context differential against PyYAML (about 34,000 mutations) shows 0 mismatches.
  3. Docs: a header-report `inexact` check can differ in verdict.
  4. A flow collection the check did not follow is refused inexactly.

## Phase 3: PR 2, Tools-Python (US4)

- [ ] T009 `REQUIRED_ABI` 0.5 and `engine-pin.json` at PR 1's merge.
- [x] T010 verify-links D-08 through the engine (drops the `d08` fallback). Fallbacks: `python-raises`, `engine-limit` and `unrepresentable` (any `TypeError`/`ValueError` from the call).
- [x] T011 `fhgm.check_models` through the engine. Fallbacks: `argument-type`, `python-raises` (every raise, marked or not), `engine-limit`, `inexact-message`, `divergence` (`FhgmResult.exact`) and `bundle-mismatch`.
- [x] T012 Both-backend tests, docs, CHANGELOG. Then the PR, green CI and a report.

## Phase 4: PR 3, Tools follow-up

- [x] T013 `TOOLKIT_COMMIT` at PR 2's merge (Tools-Python #30, `598d3a9`), `TOOLKIT_ABI_TRANSITION: ''`.
