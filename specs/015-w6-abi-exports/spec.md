# Feature Specification: W6 exports (ABI 0.5) and Tools-Python routing

**Feature Branch**: `p14-w6-abi05` (Tools), `p14-w6-engine-routing` (Tools-Python)
**Created**: 2026-12-03
**Status**: Draft
**Input**: Tools#214 W6. The engine has SeqCol level-0 digests (#268), the
`genomeReference` D-08 comparison (#269) and the full FHGM model check
(#270/#275/#278). Expose all three through the C ABI and PyO3 as ABI 0.5, and route
the toolkit's D-08 and FHGM calls through the engine under
`BIOHEADERS_ENGINE=rust`. Claim 7398622332, shape 7398729540.

## User Scenarios & Testing

### User Story 1: a C or Python wrapper computes a FASTA's SeqCol digest (P1)

A wrapper passes a FASTA (a buffer, a path or a file object) and gets the
level-0 digest, the level-1 digests, the three arrays and the warnings. A
framing refusal or input that isn't UTF-8 is a status, not an exception.

**Acceptance**: every entry of `seqcol-parity.json` gives the same projection
through Rust, C and Python.

### User Story 2: a wrapper runs the D-08 comparison (P1)

A wrapper passes the `genomeReference` value and the genome files, labelled
as the reference labels them, and gets the status, the detail text and the
indices of the matching genomes. A reference raise or an engine limit is a
status.

**Acceptance**: every entry of `genome-reference-parity.json` gives the same
projection through Rust, C and Python.

### User Story 3: a wrapper runs FHGM model checks and knows when to distrust them (P1)

A wrapper passes the carrier, any predecessors, the gate and the contract. It
gets every `FhgmReport` field and a `divergences` list. The list is non-empty
whenever the run touched a pinned divergence that `inexact` and raised
exactness don't already mark.

**Acceptance**: every entry of `fhgm-parity.json` gives the same projection
through Rust, C and Python. Every pinned divergence is marked, either in
`divergences` (on a report or a raise), in `inexact`, or as an inexact
raise. The marks are conservative, so some exact entries are marked too;
`fhgm_parity.rs` pins their number, both with every mark and with
`unicode-repr` left out (what a caller on the table's Unicode version falls
back for).

### User Story 4: the toolkit uses the engine for D-08 and FHGM (P2)

Under `BIOHEADERS_ENGINE=rust`:

- `verify-links` with a target recording a `genomeReference` uses the engine.
- `fhgm.check_models` uses the engine, still behind `BIOHEADERS_EXPERIMENTAL_FHGM`.

Each run prints what the Python path prints. Where the engine cannot prove
its result is the reference's in full (a marked divergence, an inexact text,
a bundle that differs from the toolkit's, a parent the reference reader
refuses or raises on), the Python path runs instead, traced.

### Edge cases

- Undecodable path bytes in genome labels.
- A non-finite float in `genomeReference`.
- A non-regular file or FIFO as a genome.
- A generator of predecessors, or a `str` carrier.
- A closed gate, an unknown contract.
- Bundle drift between the toolkit and the engine (a changed or extra base
  row, a changed transport overlay): `fhgm_bundle` exposes the engine's copy.
- Numbers Python reads differently (excess precision, underflow, overflow,
  `.inf`/`.nan`, integers over Python's 4,300-digit limit).
- A parent the reference reader refuses but the engine digests (a NaN, a
  non-string key, an over-limit integer, U+0085/U+2028/U+2029, invalid
  UTF-8): `ParentRow::reference`.
- A file over the limit.

## Requirements

- **FR-001**: Additive ABI 0.5. Every 0.4 symbol, constant and behaviour is unchanged. `TOOLKIT_ABI_TRANSITION: '0.5'` is set in the same PR.
- **FR-002**: C, Rust and Python field parity is exhaustive, over the three W6 manifests.
- **FR-003**: Ownership matches 0.4. Handles are opaque, owned and tag-checked, freeing NULL is safe, and borrowed outputs live as long as their handle. Every output pointer is checked for NULL.
- **FR-004**: Inputs.
  - Python accepts any C-contiguous buffer.
  - Paths may be `str`, `bytes` or `PathLike`. Labels keep surrogate escapes through placeholders.
  - C labels are UTF-8, and C paths are bytes.
- **FR-005**: FHGM divergence marker: `FhgmReport::divergences` (`ecma-whitespace`, `ecma-line-terminator`, `unicode`, `python-number`, `unicode-repr`).
- **FR-006**: Memory is documented. SeqCol streams. D-08 and FHGM hold their inputs whole, and the toolkit bounds them (`LINKS_BUFFER_LIMIT`, `MAX_LANE_BYTES`).
- **FR-007**: Toolkit fallbacks are traced, with Python error-text replay through the Python path, and Python stays the default.

## Key Entities

- `SeqColResult`: status, digest, level-1 digests, names, lengths, sequences, warnings, message, diagnostic.
- `GenomeReferenceResult`: status, match, detail, matched indices, raised, diagnostic.
- `FhgmResult`: status, report (FHGMReport attributes and lines), inexact, divergences, message, raised, diagnostic.

## Success Criteria

- **SC-001**: The ABI parity tests compare every manifest entry (`compared == entries`).
- **SC-002**: The Tools-Python suite passes in both modes, and the new both-backend tests give identical output.
- **SC-003**: CI is green on each of the three PRs.
