# Tasks: W2 writers

**Input**: `specs/009-w2-writers/` (spec, plan, research)

**Tests**: required (parity manifests, unit tests).

## Phase 1: Setup

- [x] T001 Check claims on #214, open PRs and branches; post the claim on #214 (7298799046).
- [x] T002 Spec Kit artifacts in `specs/009-w2-writers/`.

## Phase 2: US1 + US2, slice A (PR 1)

- [x] T003 [US2] `serialize.rs`: PyYAML 6.0.4 emitter port, `_Dumper`/`_FastaDumper` rules, `yaml`, `header`, `py_float_repr`; unit tests.
- [x] T004 [US1] `combine.rs`: `read_metadata`, `combine_value`, `combine_bytes`, `restamp_bytes`, `combine_path` (two passes, atomic replace, inputs refused as output).
- [x] T005 [US1] Generator `parity/generate_combine_parity.py`; manifest `tests/corpus/combine-parity.json` (1057 entries).
- [x] T006 [US2] Generator `parity/generate_serializer_parity.py`; manifest `tests/corpus/serializer-parity.json` (855 records; 1156 after review fix R1, with 301 float-lexeme records).
- [x] T007 [US1] `tests/combine_parity.rs`, `tests/serializer_parity.rs` with mutation guards.
- [x] T008 [US1] Combine unit tests: GFF3 lead with CRLF/CR, gzip input, R17 before reading, non-object record, path refusal of an input as output, restamp idempotence, verify accepts the output.
- [x] T009 `crates/CHANGELOG.md`, lib.rs docs.

## Phase 3: US3, slice B (PR 2)

- [x] T010 [US3] `serialize::json` (`json.dumps(indent=2, ensure_ascii=False)` + LF).
- [x] T011 [US3] `Engine::convert_*`: read, validate, R17 for sequence forms, write; GFF3 `##gff-version 3` lead.
- [x] T012 [US3] Convert parity manifest over the corpora (JSON/YAML/FASTA/GFA/GFF3 pairs).

## Phase 4: US4, slice C (PR 3)

- [x] T013 [US4] `vitalStats` (`FastaStats`, `nx_lx`, `gc_percent`) per `metadata.py`, with a parity manifest (871 entries) and chunk-independence checks.
- [ ] T013b [US4] Record builder (`build_record`, `check_record`, `render`, option checks, `--json` #197): not taken in W2; released on #214.

## Phase 5: slice D (follow-up)

- [ ] T014 Propose C ABI 0.3 combine/convert/serialize exports on #214; implement after agreement; PyO3 methods.

## Review fixes (independent review, Claude Sonnet 5.5 via Adam)

- [x] R1 (#246) `py_float_repr`: nearest of the shortest round-tripping strings, as CPython; 301 float-lexeme records added to the serializer manifest; checked against CPython on 2.9 million values.
- [x] R2 (#246) Documented reader/writer divergences: integers over 4,300 digits, lone surrogates, `serialize::MAX_DEPTH`.
- [x] R3 (#246) `combine_path` re-hashes in pass 2 and fails when the input changed between reads; unit test.
- [x] R4 (#246) Combine lane: pinned entry total, warning text compared, tamper guard covers rejections, messages and warnings.
- [x] R5 (#246) `serialize::MAX_DEPTH` bounds the serializers' recursion.
- [x] R6 (#247) W0 reader: a block scalar ending a text without a final line break has none (port of PyYAML `scan_block_scalar`).
- [x] R7 (#247) W0 reader: tabs refused where PyYAML refuses them, with PyYAML's messages.
- [x] R8 (#247) W0 reader: YAML 1.1 float pattern from PyYAML 6.0.4.
- [x] R9 (#247) Engine limits listed next to the parity claim (`convert` docs).
- [x] R10 (#247) Convert lane compares warning lines; `_warn_required_values` documented as the host's.
- [x] R11 (#248) `yaml::py_repr` escapes what Python's `str.isprintable` rejects (table generated from CPython 3.13); vitalStats inputs with stray 0xA0/0xAD and non-printable names.
- [x] R12 (#248) vitalStats lane: chunk independence through the strip stage (header-bearing and gzip inputs), the reference's 1 MiB framing window, tamper guard on gcContent, warnings and errors; `writers` fuzz target; JSON error positions as Python's (`column`).
