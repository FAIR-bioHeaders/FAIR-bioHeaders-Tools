# Feature Specification: W6 slice B — `genomeReference` D-08 check (engine)

**Feature Branch**: `p14-w6-genome-reference`

**Created**: 2026-12-02

**Status**: Draft

**Input**: "W6 slice B (Tools#214, inventory row 16): the `genomeReference` D-08 check of `bioheaders verify-links` (`cli.genome_reference_result`) in the engine, with parity against Tools-Python. Engine only: no C ABI or PyO3 change (ABI 0.4 is W3's). Tools-Python keeps D-08 on the Python path in `verify-links` routing until an export exists."

**Sources**: Tools #205 inventory (comment 7263817282, row 16); Tools #214 (W1 delta (b), the `verify-links` routing note "cannot default to the engine until D-08 lands", the W6 claim 7363180464); FAIR-bioHeaders-Specification spec 007 research D-08 and contracts/cli.md (`verify-links`); Tools-Python `bioheaders/cli.py` `genome_reference_result`, `_parent`, `_links_report` at `3380f95`; the W3 header report (#264, `specs/011-*`), whose genome match already holds the single-genome case.

## Clarifications

### Session 2026-12-02

Answered from the tasking, spec 007 and the reference, without asking the user, as the tasking directs.

- Q: Does D-08 compute a SeqCol digest now that slice A can? → A: No. Spec 007 D-08 says the check "never computes a SeqCol digest": an accession plus SeqCol is an assertion compared with another assertion. Computing one from the genome's bytes would be a contract change for the specification, not this slice.
- Q: How are parents read? → A: As the reference's `_parent(path)` reads them (W3's `read_parent`): the container from the name, the FHR-family checksum, the header type from the schema URL (and the legacy `/fhr.json` rule), the metadata. This differs from `verify_parent_links`' family classification on purpose; it is the D-08 reference's own reader.
- Q: What does the API look like? → A: `Engine::genome_reference_result(reference, parents) -> GenomeReferenceResult { status, detail, matched }`, with `HeaderReportError` for what the reference raises. This PR adds only that API; `verify_parent_links`' report and verdicts are unchanged (they cross the C ABI). **No caller is part of this slice.** A `verify-links` caller would take `reference` from the target's metadata (`ParentLinkReport::target_report`), print `genomeReference <accession>: <status> (<detail>)`, add `matched` to its used parents and fold the status into the exit code, as `_links_report` does; that caller is a follow-up and needs its own parity lane against `_links_report` output.
- Q: One implementation or two? → A: One. W3's `genome_match` now calls the same core with its single genome; W3's 2,170-entry parity is unchanged.

### Limits of this slice's evidence

- **The reference value goes through the JSON loader in the parity lane.** The manifest stores each `genomeReference` as JSON, and the Rust test reads it with the engine's JSON reader. Values that only arise from YAML headers (duplicate keys, YAML dates and timestamps, YAML-only scalar forms) are therefore not exercised here; the caller-side follow-up, which reads `genomeReference` from real headers, must cover them.
- **Engine limits.** A parent over an engine limit (header bytes or lines, YAML nodes or depth, scalar size) gives `HeaderReportError::Limit`, where Python has no limit and returns a result. This is existing W3 behaviour of `read_parent`, unchanged here; no manifest entry reaches a limit.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - `verify-links` D-08 from the engine (Priority: P1)

A caller verifying an FHGFF3 annotation's links gets the `genomeReference` result for any set of supplied parents, as Tools-Python prints it.

**Independent Test**: The parity manifest: every call's status, detail text and matched parents equal the reference's, or the engine raises the same exception (type always, text where it says it is exact).

**Acceptance Scenarios**:

1. **Given** no FHR genome among the parents, **Then** `not checked (no FHR genome supplied)`.
2. **Given** FHR genomes none of which records a string `seqcol_id`, **Then** `not checked (<labels>: no seqcol_id recorded)`.
3. **Given** recorded genomes, **Then** `matched (<labels>)` for those whose `seqcol_id` equals the reference's and whose `accessionID.name`, if recorded, equals its `accession` (Python equality); otherwise `not matched (<label> records seqcol_id <id>; ...)`.
4. **Given** an `accessionID` that is truthy but not an object, or a `genomeReference` that is not an object, **Then** the reference's `AttributeError`; an unreadable parent raises the reference's `ValueError` or PyYAML error.

## Requirements *(mandatory)*

- **FR-001**: `Engine::genome_reference_result` ports `cli.genome_reference_result` with parents read as `cli._parent`, never panicking.
- **FR-002**: The W3 header report uses the same core (no second implementation).
- **FR-003**: A parity manifest generated from Tools-Python main, committed as data, with an exact entry count, the inexact PyYAML messages pinned by exact class (`yaml_class`, recorded by the generator), outcome floors and a tamper guard.
- **FR-004**: No new dependency, no C ABI or PyO3 change, MSRV 1.85.

## Success Criteria *(mandatory)*

- **SC-001**: Every manifest entry equal to the reference (59 PyYAML texts pinned as the engine's own, by their exact PyYAML class, `yaml.scanner.ScannerError`); W3's parity unchanged.
- **SC-002**: CI green; independent review by a different model before Adam merges.
