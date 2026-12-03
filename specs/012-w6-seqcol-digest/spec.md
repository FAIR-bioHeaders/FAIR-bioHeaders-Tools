# Feature Specification: W6 slice A — SeqCol level-0 digest generation (engine)

**Feature Branch**: `p14-w6-seqcol-digest`

**Created**: 2026-12-02

**Status**: Draft

**Input**: "W6 slice A (Tools#214, inventory row 17): compute the GA4GH sequence collection level-0 digest for a FASTA (the `names`, `lengths` and `sequences` arrays, sha512t24u of the uppercase sequence, canonical JSON, level 1 then level 0), streaming, with gzip/BGZF input and FHR-headed files (the `;~` header skipped). Parity with the reference chain of the ruling, over the specification corpora, the toolkit's FASTA files and mutations, with exact pinned counts, a tamper guard and the ruling's four parity vectors. Engine only: no C ABI or PyO3 change (ABI 0.4 is reserved for W3)."

**Sources**: Tools #205 inventory (comment 7263817282, row 17 and decision D-2); Tools #214 (ordering note 7335055096, W6 claim 7363180464); the SeqCol ruling, FAIR-bioHeaders-Specification#296 comment 7219639426 (Tools-Python owns the phase; reference refget 0.14.0 + gtars 0.12.0; four parity vectors); Tools #150 (the pointer); spec FHGM `development/examples/s6k/verify_reference.py`; the GA4GH SeqCol specification; gtars 0.12.0 `gtars-refget/src/fasta.rs` (`parse_fasta_file`) and refget 0.14.0 `refget/utils.py`; W1–W3 house style (specs 008–011).

## Clarifications

### Session 2026-12-02

Answered from the tasking, the ruling and the reference, without asking the user, as the tasking directs.

- Q: Bridge first, or Rust directly (D-2)? → A: Rust directly, with the reference chain as the oracle. Proposed on #214 (7363180464); proceeding unless David objects. Tools-Python keeps the CLI and user-facing ownership the ruling gives it; it reaches the engine once an export exists.
- Q: Which reference — `verify_reference.py` or refget? → A: The ruling's chain, `refget.utils.seqcol_digest(fasta_to_seqcol_dict(path))` with refget 0.14.0 and gtars 0.12.0. `verify_reference.py` is the preserved evidence: its own FASTA reader (`line.strip()`, `split()[0]`, `.upper()`) agrees with gtars on NCBI files, and its digest code (names and sequences only, `json.dumps(..., separators, sort_keys)`) agrees with refget, but its reader differs on edge cases (it strips leading whitespace, splits names on Python whitespace) and it is not the pinned chain.
- Q: Which arrays? → A: `names`, `lengths` and `sequences`, each with its level-1 digest; the level-0 digest covers the inherent attributes `names` and `sequences` only (refget `DEFAULT_INHERENT_ATTRS`, the seqcol schema's `inherent`). refget's level 1 also has `sorted_name_length_pairs` and `sorted_sequences`; they do not affect level 0 and are not computed here.
- Q: How is the FASTA read? → A: Exactly as gtars 0.12.0 reads it (see the module documentation and research R1), not as the toolkit's vitalStats reads it: the digest is only useful if it equals what refget-based services compute. Where the FHR framing rules apply (a late `;~` line, a byte order mark, bad gzip), the engine's strip stage refuses first.
- Q: Where does the result go? → A: A Rust API only: `Engine::seqcol_reader`/`seqcol_bytes` returning `SeqCol` (the arrays) with `level1()` and `digest()`. No C ABI, PyO3 or Tools-Python change; exports are coordinated on #214 after W3's ABI 0.4.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A FASTA's SeqCol digest from the engine (Priority: P1)

A caller (later the Tools-Python CLI, the D-08 check of slice B, an FHGFF3 `genomeReference` writer) gets the level-0 digest, the level-1 digests and the arrays of a FASTA, plain, gzip or BGZF, with or without an FHR header, in constant memory with respect to sequence length.

**Independent Test**: The parity manifest: every entry's level-0 digest, level-1 digests and record count (and, for named cases, the arrays) equal the reference's, or its error equals the reference's text; reading in chunks of 1, 2, 3, 7, 64 and 65,537 bytes changes nothing.

**Acceptance Scenarios**:

1. **Given** a FASTA the reference digests, **When** the engine reads it, **Then** the level-0 digest, the three level-1 digests and the count equal the reference's.
2. **Given** an FHR-headed FASTA (plain, gzip or BGZF), **When** read, **Then** the header lines are skipped and the digests equal the reference's for the same file.
3. **Given** a FASTA that is not UTF-8, **When** read, **Then** it is an error whose text is the reference's (`stream did not contain valid UTF-8`).
4. **Given** a late `;~` line or a byte order mark, **When** read, **Then** the engine refuses it with the framing diagnostic (R10, R7), where the reference digests the line as sequence or loses records: a pinned divergence.

### User Story 2 - The ruling's vectors gate any replacement (Priority: P1)

The ruling requires any Rust implementation to pass its four parity vectors before replacing the Python one.

**Independent Test**: The four vectors' level-1 data is committed and checked in CI (level 1 to level 0, and the arrays for the three small ones); with `FH_SEQCOL_NCBI` set to a directory holding the NCBI files, the engine reads each file (gzip) and must give the ruling's digest and count.

## Requirements *(mandatory)*

- **FR-001**: `Engine::seqcol_reader(reader)` and `Engine::seqcol_bytes(bytes)` return `SeqCol { names, lengths, sequences }` or `SeqColError::{Framing, Data, Engine}`; never panic (the engine's `guard`).
- **FR-002**: Records, names, sequence bytes and lengths follow gtars 0.12.0 `parse_fasta_file` exactly (research R1).
- **FR-003**: Sequence identifiers are `SQ.` + sha512t24u of the record's sequence bytes; level-1 digests are sha512t24u of refget's canonical JSON of each array; the level-0 digest is sha512t24u of the canonical JSON of `{"names", "sequences"}` level-1 digests.
- **FR-004**: Input goes through the strip stage: gzip/BGZF decoded, the FHR header removed, framing refused as elsewhere in the engine.
- **FR-005**: Memory does not grow with sequence length (records' names and digests only, and the longest whitespace run inside a line).
- **FR-006**: A parity manifest generated from the reference chain, committed as data, with an exact entry count, every divergence pinned by class and count, and a tamper guard showing that the test notices changed digests, counts, arrays and errors.
- **FR-007**: No new dependency, no C ABI or PyO3 change, MSRV 1.85.
- **FR-008**: A line ending of CR alone after the header gives the `LONE_CR` warning; framing errors win over bytes that are not UTF-8 wherever they are (research R3).
- **FR-009**: The divergent entries are pinned by manifest index as well as by class, and R7/R10 entries are checked against their own bytes (a byte order mark; a `;~` line after a record).

## Regenerating the manifest

The manifest pins the SHA-256 of every FASTA it reads from the specification corpora and from the toolkit's `tests/` and `examples/`. When one of them changes on purpose, `seqcol_parity` fails with "input bytes drift from the manifest" and says how to regenerate: rerun `parity/generate_seqcol_parity.py` (its docstring gives the reference environment, Python 3.12 with refget 0.14.0 and gtars 0.12.0, and how to fetch the NCBI files), then update `EXPECTED_ENTRIES`, `EXPECTED_EXACT`, `EXPECTED_DIVERGENCES` and `DIVERGENT_ENTRIES` in `tests/seqcol_parity.rs` after checking each change.

## Success Criteria *(mandatory)*

- **SC-001**: Every manifest entry is exact parity or a pinned divergence; the counts are pinned.
- **SC-002**: The four ruling vectors reproduce from the NCBI files (local receipt) and from their committed level-1 data (CI).
- **SC-003**: CI green on the PR; independent review by a different model before Adam merges.
