# Feature Specification: W1 parent-link and strip exports

**Feature Branch**: `p14-w1-parentlink-p2p3` (slice A); `p14-w1-strip-export` (B); `p14-w1-parentlink-export` (C); Tools-Python `p14-w1-engine-routing` (D)

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "W1 Rust-port wave for FAIR-bioHeaders-Tools (Project 14, Tools #214, inventory rows 3 and 4): (A) fix parent-link findings P2 and P3 plus the ratification conditions; (B) export the framing-only strip writer (#231) through the C ABI (0.1 → 0.2, additive) and PyO3, plain output only; (C) export parent-link verification through the ratified C ABI 0.2 builder shape and a PyO3 method; (D) Tools-Python follow-up routing `bioheaders strip` and `verify-links` through the engine under `BIOHEADERS_ENGINE=rust`."

**Sources**: the [Rust-port inventory](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/205#issuecomment-7263817282) rows 3 and 4; the [wrapper-owner ratification](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/214#issuecomment-7263775462); the [P2/P3 routing handoff](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/214#issuecomment-7263615972) and findings `r4733115132` and `r4733115141` on #229; David's [2026-11-30 ordering note](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/214#issuecomment-7284788935); and the claim [7289991536](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/214#issuecomment-7289991536).

## Clarifications

### Session 2026-11-30

Answered from the ratification (7263775462), the inventory and David's 2026-11-30 note, without asking the user, as the tasking directs.

- Q: Where do the parent-count and label-byte limits live, per call or on the engine? → A: On the engine, as two new limit kinds (`parent_link_parents`, `parent_link_label_bytes`, default 4096 each). This follows the existing limit pattern, and it's the only way C callers can raise them, because the ratified `fh_engine_verify_parent_links` takes `flags` only.
- Q: Is a strip framing rejection a call error or a verdict? → A: A verdict: `FH_OK` with a result whose status is *rejected* and which carries the diagnostic. This follows the fhcore.h rule "a verdict is FH_OK with a result". I/O and invalid-container failures stay call errors.
- Q: Does a *compared, no match* parent keep a parent-scoped diagnostic? → A: Yes. It keeps `C3.parent-not-recorded` (warning), with message text saying it was compared. No new registry code is added: the claim's `C3.link-mismatch` already carries the failure, and the reference CLI also prints such a parent as "not a recorded parent".
- Q: What does a parent row's report hold? → A: The parent's full `Operation::Verify` report, exposed read-only. The aggregate status stays C3-only (Info-2).
- Q: How does a Python caller give a parent container? → A: An optional third tuple element (`(label, data)` or `(label, data, container)`), default `"auto"`.
- Q: How does strip stream across the C ABI without callbacks? → A: A path-to-path entry point (`fh_engine_strip_file`) that mirrors `fh_verify_file`. Atomic replacement stays the caller's job, as in the bridge CLI. PyO3 also streams between Python binary file objects, so the toolkit keeps its BGZF and stdout writers.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Parent-link verdicts agree with the reference (Priority: P1)

A pipeline author (Nextflow `verify_links`, the MP wrong-parent and tamper checks, the NPP parent layer) checks a derived file against candidate parent files. The engine's verdict for every claim and every supplied parent must agree with toolkit 0.13.1 `verify-links`. A parent that yields no digest must never turn a claim into a failure, and a parent that was compared but didn't match must be distinguishable from one that nobody claimed.

**Why this priority**: The export (Story 3) would freeze the classification. Exporting a known parity defect is ruled out by the ratification (condition 4) and by David's ordering note.

**Independent Test**: Run the engine on regression vectors built from the C-FHT corpus. Compare each claim verdict and parent disposition with the outcome the reference `_verify_links`/`_parent` gives on the same inputs.

**Acceptance Scenarios**:

1. **Given** a claim of type T and a supplied parent of type T whose checksum can't be recomputed (a missing or malformed checksum line), with no other parent matching, **When** links are verified, **Then** the claim is *not checked* (no readable parent of the type), the parent is *unchecked*, and the aggregate is *not run* (or *fail* only under `require_all`).
2. **Given** a claim of type T, one parent of type T with a different digest, and one unreadable parent, **When** links are verified, **Then** the claim *fails*, the compared list names only the digestible parent, and that parent's disposition is *compared, no match*, not *not recorded*.
3. **Given** a parent with a digest that no claim cites and no failing claim compared, **When** links are verified, **Then** its disposition stays *not recorded*.
4. **Given** two parents with the same label, **When** links are verified, **Then** verdicts identify each by its call-order index, and both rows keep their labels.

---

### User Story 2 - Wrappers strip headers through the shared engine (Priority: P1)

A wrapper author (Python today; Julia and Perl later through the C ABI) needs header removal that matches the Rust engine byte for byte. Plain output, from plain or gzip/BGZF input, must not require reimplementing framing.

**Why this priority**: Strip is the payload-recovery step of Galaxy, Nextflow and the MP chain. The engine already implements it (#231). Only the export is missing.

**Independent Test**: Through the C ABI and through PyO3, strip every input in #231's digest manifest. The output SHA-256 and the counters must equal the manifest's, and rejected inputs must give the same diagnostic code.

**Acceptance Scenarios**:

1. **Given** a FASTA/GFA/GFF3 file with a header, **When** it is stripped in memory, **Then** the payload is the input minus the header lines and the counters report the removed lines and bytes.
2. **Given** a file with a late header line, **When** it is stripped, **Then** the call returns a *rejected* result carrying the R10 diagnostic and no payload. It is a verdict, not a call error.
3. **Given** a gzip/BGZF input, **When** it is stripped, **Then** the output is the plain decompressed payload.
4. **Given** a metadata container, **When** strip is requested, **Then** the call fails with *invalid argument*.
5. **Given** a large file, **When** it is stripped by path or by file object, **Then** the payload is streamed without being held in memory, and a late rejection reports the bytes already written.

---

### User Story 3 - Wrappers verify parent links through the shared engine (Priority: P2)

A wrapper passes a target and N parents, each with a display label and a container. It reads back typed verdicts that identify parents by index, so it can return its own path objects, and it reads each parent's own validity report without hashing twice.

**Why this priority**: This is the next step after Story 1. Python `verify-links` can't route to the engine without it.

**Independent Test**: Run the C-FHT C3 vectors through the C ABI and through PyO3, and compare them field by field with the Rust API result.

**Acceptance Scenarios**:

1. **Given** a label that is not valid UTF-8 (C callers), longer than the label limit, or more parents than the parent limit, **When** links are verified, **Then** the call fails with *invalid argument* and returns no verdict. Raising the limit through engine options makes the same call succeed.
2. **Given** a label containing a newline, ANSI escapes or bidi overrides, **When** a diagnostic names it, **Then** the message text shows it escaped, while the structured label field returns the bytes verbatim.
3. **Given** a gzip parent, **When** links are verified, **Then** its digest is recomputed from the decompressed bytes, as in the Rust API.
4. **Given** the caller frees the parent builder and the parent buffers right after the call, **When** it reads the result, **Then** every accessor still works: results never borrow from the builder or the inputs.

---

### User Story 4 - The Python toolkit routes strip and verify-links through the engine (Priority: P3)

A Tools-Python user who sets `BIOHEADERS_ENGINE=rust` gets engine-backed `strip` and `verify-links`. The output bytes, stdout text and exit codes stay those of the Python default, and engine-side rejections replay through the Python path so the error text is unchanged.

**Why this priority**: It depends on B and C being merged and pinned. Engine mode stays opt-in.

**Independent Test**: Run the toolkit suite in both engine modes with an empty divergence trace.

**Acceptance Scenarios**:

1. **Given** `BIOHEADERS_ENGINE=rust`, **When** `bioheaders strip in.fa.gz out.fa.bgz` runs, **Then** the engine strips the input, the Python layer writes BGZF atomically, and the output bytes equal those of Python mode.
2. **Given** `BIOHEADERS_ENGINE=rust` and a record with `genomeReference` or a legacy `/fhr.json` parent, **When** `verify-links` runs, **Then** the Python path is used (D-08 and the quirk aren't in the engine), and the result is unchanged.

### Edge Cases

- No parents and no claims: aggregate *not run*, no failure.
- A parent whose header selects no schema but has a digest: it can still match by digest. It is never "same type".
- A parent that is both matched by one claim and compared by another failing claim: *recorded match* wins.
- Zero-length label (allowed: labels need not be unique or non-empty) and zero-length parent data (no header: *unchecked*, code `no-header`).
- NULL builder, NULL output pointers, out-of-range indices: `FH_E_NULL_ARG`/`FH_E_RANGE`.
- Strip of empty input: identity (empty payload, zero counters).
- Strip of header-only input: empty payload.
- Panics are contained and returned as *internal* errors on every new entry point.

## Requirements *(mandatory)*

### Functional Requirements

**Slice A: parent-link engine (P2, P3, ratification conditions 1–3, 5 and Info-2)**

- **FR-001**: Only parents with a recomputed digest may be counted as *compared* for a claim (P2). If same-type parents exist but none has a digest, the claim is *not checked* with reason *no readable parent of type*.
- **FR-002**: A parent that has a digest, answers no claim, and was compared by at least one failing claim MUST get the new disposition *compared, no match* (P3). *Recorded match* takes precedence over it, and it takes precedence over *not recorded*.
- **FR-003**: Claim verdicts MUST identify parents by 0-based call-order index (pass: matching indices; fail: compared indices; not-checked/no-readable: the unreadable indices). Each parent row MUST carry its label, its disposition and its own full read report.
- **FR-004**: The call MUST reject more parents than the parent-count limit, or any label longer than the label-byte limit, with *invalid argument* before reading any input. Both limits default to 4096 and can be lowered or raised (with provenance) through the engine's limit options.
- **FR-005**: Diagnostic message text that includes a label MUST escape C0 and C1 controls, DEL and Unicode bidi controls. Structured fields keep labels verbatim.
- **FR-006**: The target and each parent MUST take an explicit container (default *auto*).
- **FR-007**: Regression vectors MUST pin each P2/P3 scenario to the reference outcome, and the existing C-FHT lane MUST stay 93/93.

**Slice B: strip export (ABI 0.2)**

- **FR-010**: The C ABI MUST expose an in-memory strip that returns a result handle with status (*stripped* or *rejected*), the payload (borrowed), the counters, and the rejection diagnostic's code, rule, message and integer fields.
- **FR-011**: The C ABI MUST expose a streaming file-to-file strip, path as OS bytes, plain output, with the same result handle (no payload accessor) and the count of bytes written before any rejection.
- **FR-012**: PyO3 MUST expose strip for bytes-like input (returning the payload), for paths, and for binary file objects (streamed to a writable binary file object), with the same status, counters and diagnostic.
- **FR-013**: `ABI_VERSION` MUST become 0.2. Every 0.1 symbol and constant keeps its signature and value.
- **FR-014**: Parity: every non-skipped #231 manifest entry stripped through the C ABI and PyO3 MUST match the manifest's output digest (or rejection code).

**Slice C: parent-link export (ABI 0.2)**

- **FR-020**: The C ABI MUST implement the ratified builder and result shape (`fh_parent_set_*`, `fh_engine_verify_parent_links`, `fh_parentlinks_*`) with the ratified constants, plus `FH_LIMIT_PARENT_LINK_PARENTS` and `FH_LIMIT_PARENT_LINK_LABEL_BYTES`.
- **FR-021**: The C ABI MUST validate label UTF-8 and return `FH_E_INVALID_ARGUMENT` for invalid bytes.
- **FR-022**: Results MUST own copies of everything they expose. Freeing the builder or the input buffers after the call MUST NOT affect them.
- **FR-023**: PyO3 MUST expose `verify_parent_links(target, parents, *, require_all, target_container)` with `parents` as `(label, data[, container])` tuples, returning claims with index lists and parent rows with label, disposition, code and report.
- **FR-024**: Parity: the C-FHT C3 vectors through the C ABI and PyO3 MUST equal the Rust API result.

**Slice D: Tools-Python routing (follow-up)**

- **FR-030**: Under `BIOHEADERS_ENGINE=rust`, `strip` and `verify-links` MUST use the engine where it covers the case and keep the Python default otherwise. An engine rejection MUST replay through Python so the exception text is unchanged. `REQUIRED_ABI` and the engine pin MUST move to 0.2 together with a Tools `main` commit.

### Key Entities

- **Parent input**: label (display text), container, bytes.
- **Parent row**: label, disposition (*recorded match*, *not recorded*, *unchecked* with code and message, *compared no match*), read report.
- **Claim**: header index, header type, checksum, relationship, verdict with parent indices.
- **Strip result**: status, payload or bytes written, counters, rejection diagnostic.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: 100% of P2/P3 regression vectors agree with the reference classification. C-FHT stays 93/93 with 0 NOT_RUN.
- **SC-002**: 100% of the #231 manifest entries reproduce through both the C ABI and PyO3.
- **SC-003**: 100% of the C-FHT C3 vectors give identical verdicts through the Rust API, C ABI and PyO3.
- **SC-004**: Every ABI 0.1 test passes unchanged against ABI 0.2.
- **SC-005**: CI is green on every PR (all Rust targets, MSRV 1.85, `cargo deny`, notices).

## Assumptions

- The ratification (7263775462) is accepted. David's 2026-11-30 note confirms it is not an open decision.
- Development ABIs match exactly (decision 14), so B and C share ABI 0.2 as long as no `core-v*` tag falls between them. The pin pair in Tools-Python moves once, after both merge.
- The Rust parent-link API is not yet published as a crate, so changing its types (indices, rows, containers) is free now.
- Out of scope: `genomeReference` D-08, the path/stream parent variant (`fh_parent_set_add_file`), BGZF output from the engine, and R/Julia/Perl bindings.
