# Feature Specification: Shared binding layer and host file-safety specification

**Feature Branch**: `021-shared-binding-layer`

**Created**: 2026-12-23

**Status**: Draft (specified, clarified and planned; nothing here is implemented)

**Input**: Maintainer scope for a new FAIR-bioHeaders-Tools phase, "shared binding layer + host
file-safety spec", which lands after specs/020 P12 (Wasm interface 0.12, `migrate`) and before
P13 (the 0.11.0 release). It was prompted by five P12 review rounds that each found a
hand-written Wasm memory estimate that missed a case (rounds 1 to 4 a trap, round 5 a bound that
was not an upper bound at the 1,000-digit edge), and by JS and Java each re-implementing host
file safety, with a lexical `..` same-file bypass through symbolically linked directories.

## Scope

The Rust engine (`crates/fair-bioheaders-tools`) has three bindings: the C ABI
(`crates/fair-bioheaders-tools-capi`, ABI 0.8), PyO3 (`crates/fair-bioheaders-tools-python`) and
Wasm (`crates/fair-bioheaders-tools-wasm/src/api.rs`, interface 0.12 on `main` since P12 merged
as Tools#389). Two hosts run over Wasm: JavaScript (`crates/fair-bioheaders-tools-wasm/js/index.js`) and
Java (`crates/fair-bioheaders-tools-wasm/java/.../core/`). The Python package's wrapper
(`crates/fair-bioheaders-tools-python/python/fair_bioheaders_tools/__init__.py`) is a third host that writes files itself.

Code references are `path:line` on `main` at `9bb3d5b` (P12 merged, Tools#389). Short names:
`strip.rs`, `combine.rs`, `json.rs`, `yaml.rs`, `value.rs` and `migrate/...` are under
`crates/fair-bioheaders-tools/src/`, and `__init__.py` is the Python wrapper above.

This phase delivers:

1. **One shared binding layer** in Rust that the C ABI, PyO3 and Wasm all call for: reading an
   operation's options into engine values; building the result and error documents; mapping
   engine failures to the binding's usage-error codes and reasons; and sizing the memory a call
   needs from parsed values, not from raw text. In Wasm, room reservation is designed so that it
   cannot under-count.
2. **One written host file-safety specification** and **one shared, data-driven case set** that
   the JS and Java hosts run and that is checked against the Rust engine.
3. **The decided items** listed under [Decided items](#decided-items).
4. **A bug hunt**: every binding is reviewed as it moves onto the shared layer.

Out of scope: new operations or options; any schema or rule change (Specification authority);
the downstream host repositories (Tools-Python, Tools-JavaScript, Tools-Java), which take the
result through their normal pins; the 1.0 stability mechanics (specs/020 P14); and the Python
retirement lanes (Tools#215, Tools#266, Tools-Python#50).

### Decided items

Decided by the maintainers before this specification; recorded here, not reopened:

- **D1** Close the Windows same-file gap with the `same-file` crate as a `cfg(windows)`-only
  dependency of the engine. The engine stays `#![forbid(unsafe_code)]`
  (`crates/fair-bioheaders-tools/src/lib.rs:28`).
- **D2** Fix the contradictory Windows-identity text in
  `specs/020-spec-v1-support/contracts/migrate.md` and the T054a item 8 note in
  `specs/020-spec-v1-support/tasks.md` (see FR-034).
- **D3** Add Windows engine tests to CI (`.github/workflows/rust.yml`), run only when engine code
  changes.
- **D4** Add `MigrateError::out_of_memory_message()` (promised to David when Tools#383 closed).
- **D5** Fix PyO3 `_descriptor_number`
  (`crates/fair-bioheaders-tools-python/python/fair_bioheaders_tools/__init__.py:885-898`):
  `int(rest)` on `/dev/fd/<thousands of digits>` raises Python's integer-string digit-limit
  `ValueError`, and a shorter number past `u32::MAX` is returned as a large `int` instead of
  `None`; the engine's `descriptor_number` (`crates/fair-bioheaders-tools/src/strip.rs:1203-1219`)
  returns `None` past `u32`.
- **D6** Investigate the ~2 s per call for an options object with ~45,000 keys (a possibly
  quadratic duplicate-key check).

## Clarifications

### Session 2026-12-23 (resolved from the code and the maintainer decisions)

- Q: Which released interfaces constrain this phase? → A: Only those in `core-v0.10.0`: C ABI 0.7,
  Wasm interface 0.10, and the PyO3, JS and Java surfaces that shipped with them. `migrate`, C ABI
  0.8 and Wasm 0.11/0.12 are unreleased (`core-v0.10.0` has `ABI_VERSION = (0, 7)` and
  `WASM_INTERFACE = (0, 10)` and no `migrate` module), so their surfaces may still change before
  0.11.0. Released behaviour changes only with a deprecation path (FR-050).
- Q: Does the C ABI version move? → A: No bump is planned. The shared layer is internal; the
  exported symbols and their document bytes stay as at the phase's start, except for the bug
  fixes this phase lists. If a fix must change an ABI 0.8 symbol that Tools-Python already
  requires, the change follows `release/ENGINE-RELEASE.md` "Changing the ABI" (three PRs, with
  `TOOLKIT_ABI_TRANSITION`) and the plan records why (FR-051).
- Q: Does the Wasm interface move? → A: To 0.13 only if an export's signature, a document's
  shape or a failure's `reason` changes. A refactor with byte-identical results keeps 0.12.
  Both hosts check the minor exactly (`index.js` `WASM_INTERFACE`), so a bump moves the JS and
  Java hosts in the same PR (FR-052).
- Q: Which key style do shared documents use? → A: One document tree, written in either style:
  `snake_case` for Wasm and PyO3, `camelCase` for the C ABI (today the C ABI rewrites the tree
  in `camel_document`, `crates/fair-bioheaders-tools-capi/src/lib.rs:5662`). The style is a parameter of the writer, never a
  second builder (FR-004).
- Q: What does "cannot under-count" mean for Wasm room? → A: Every reservation is an upper bound
  by construction, not an estimate tuned to tests: a document is sized by a counting pass of the
  same writer that then writes it into one buffer of that size (as `parentlinks_document`
  already does); a reader's room is bounded per input byte and per node, with nodes bounded by
  the bytes that can form them (each JSON node takes at least one byte of text), never by a
  delimiter count that escapes can hide; room for later calls of a stream is computed from the
  values the first call parsed. A measuring oracle (FR-014) checks the bound against the actual
  peak for every parity case and every sweep step.
- Q: What do the file-safety cases compare? → A: Outcomes, not message text: the result class
  (success, `bad-options`, `same-file`, I/O error code 6, state error code 5), the roles a
  `same-file` error names, and the file system afterwards (target bytes, mode bits, link kept,
  no temporary file left). Each host keeps its own message wording (FR-025).
- Q: Where do the specification and the cases live? → A: In this repository, beside the engine:
  the written specification as a contract under `specs/021-shared-binding-layer/contracts/`, the
  cases as one data file the Rust, JS and Java test suites all read. The downstream host
  repositories may vendor them later; that is outside this phase.
- Q: Windows identity, exactly? → A: Volume serial number and file index through the `same-file`
  crate (D1), for both the pairwise check and the recheck of the opened input against the
  handle. The canonical-path fallback is removed on Windows; it stays only for targets that are
  neither Unix nor Windows (FR-030, FR-031).
- Q: What is the `out_of_memory_message()` contract? → A: `Some(&str)` with the message of an
  `OutOfMemory` error (the text inside, without the `"out of memory: "` prefix that `Display`
  adds, `crates/fair-bioheaders-tools/src/migrate/mod.rs:541`), `None` for every other variant. It is public and stable, so a
  binding no longer matches on the `#[non_exhaustive]` variant's fields (FR-041).

### Session 2026-12-23 (Adam's answers; all five recommendations accepted)

- Q: How far does the shared layer reach in this phase? → A: `migrate` and engine options,
  plus every Wasm export that reserves room by a hand-written estimate today (the report
  document, header report, parent links, FHGM, combine and strip documents, SeqCol and vital
  stats documents), with their C ABI and PyO3 counterparts moved onto the same document
  writers. Bindings with no estimate and no duplication are not rewritten. (Q1, option B)
- Q: Do the JS and Java file-safety cases also run on Windows in CI? → A: Yes: a Windows Node
  and Java lane that runs only the shared case set, and only when host file-safety code or the
  cases change. (Q2, option B)
- Q: Does the file-safety specification also cover the strip and combine output writers, not
  only `migrate`? → A: Yes, as two named profiles of one specification: "replace-only"
  (`migrate`) and "replace-or-in-place" (strip, combine), with cases for each. The engine's write
  paths (`temporary_beside`, `strip.rs:1334`, used by strip and combine; `migrate`'s
  `AtomicOutput`) and its same-file checks (`strip.rs:1306` `same_file`; `migrate/paths.rs`
  `check_paths`) share one implementation. Released strip and combine behaviour does not change
  except for listed bug fixes. (Q3, option B)
- Q: Does the Python wrapper count as a host that must pass the shared case set? → A: Yes, for
  the profile it implements ("replace-or-in-place": `_replace`, `_same_file`,
  `__init__.py:901-971`). (Q4, option A)
- Q: How do the JS and Java hosts treat file names that are not valid UTF-8? → A: Hosts take
  names only as the platform gives them (a JS `Buffer` or `URL` path, a Java `Path` from the file
  system) and never re-encode them; a name a host cannot represent exactly is `bad-options`, never
  a lossy match. Cases tagged `non-utf8` run on Linux. (Q5, option A)

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A Wasm call never traps for lack of memory (Priority: P1)

A JavaScript or Java application runs the engine in Wasm with whatever memory the module has left.
Whatever the input and options, each call either returns its result or fails with `FH_E_RANGE`
(and an error document when that fits). The instance never traps and is never poisoned by memory
running out.

**Why this priority**: a trap loses the instance and the caller's state. Four P12 review rounds
each found a new trap (ledger option and entry room; a long ledger source name cloned per entry;
`\u`-escaped delimiters cancelling a stream's later-call room; a number's source text, longer than
its canonical text, copied by later calls), and round 5 found a bound that was not an upper bound. Estimates written by hand per
export keep missing cases.

**Independent Test**: run the existing free-memory sweeps (`js/test/api-memory-1` to `-11`, the
Java sweeps) and new sweeps for each export moved onto the layer, plus the measuring oracle over
the parity corpus. Delivers value alone: hosts stop trapping, whatever else this phase does.

**Acceptance Scenarios**:

1. **Given** any export and any free-memory step in the sweep suites, **When** the call runs,
   **Then** it returns its result or `FH_E_RANGE`, never a trap.
2. **Given** an options document whose strings hold escaped delimiters (`\u002c`, `\u005b`,
   `\u007b`, `\u003a`), **When** a migrate stream is made and fed, **Then** the room each call
   reserves is at least the memory it uses, as the oracle measures.
3. **Given** a ledger source name of `metadata_bytes` and a ledger of many entries, **When** the
   ledger is merged, **Then** the room covers every copy of the name the merge makes.
4. **Given** any parity case, **When** the oracle measures the call's peak, **Then** the reserved
   room is at least that peak.

---

### User Story 2 - The same options give the same documents and errors in every binding (Priority: P1)

A maintainer changes how an option is read or how a document is written once, in the shared layer,
and the C ABI, PyO3 and Wasm all follow. A host author sees the same usage-error codes and
reasons for the same mistake, whichever binding they use.

**Why this priority**: each binding re-implements options reading, document building and error
mapping today (for `migrate`: `crates/fair-bioheaders-tools-capi/src/lib.rs:5687-5731`,
`crates/fair-bioheaders-tools-python/src/migrate.rs:107-310`,
`crates/fair-bioheaders-tools-wasm/src/api.rs:1726-1964`), so every fix lands three times and drifts.

**Independent Test**: the parity corpus (44,607 cases on `main` after P12,
`crates/fair-bioheaders-tools-wasm/tests/parity_cases.rs:4367`) stays Wasm == native byte for byte; a new cross-binding table runs
each options and error case through the C ABI, PyO3 and Wasm and compares the documents (after
the key-style mapping) and the codes and reasons.

**Acceptance Scenarios**:

1. **Given** the same options document, **When** it is given to the C ABI, PyO3 and Wasm,
   **Then** the three accept or refuse it alike, with the same usage code and pointer.
2. **Given** any engine failure, **When** each binding reports it, **Then** the code, the reason
   and the error document (key style aside) are the same.
3. **Given** a binding moved onto the layer, **When** the review for that move ends, **Then** its
   findings are fixed or recorded as issues before the next binding moves.

---

### User Story 3 - JS, Java and the engine agree on file safety (Priority: P1)

A user migrates a file from the CLI, from Python, from Node or from Java. The same paths give the
same outcome: the same pairs are refused as the same file, the same targets are refused as not
regular, the output appears atomically or not at all, and no input is ever overwritten.

**Why this priority**: JS and Java each wrote their own file safety; both had a lexical `..`
same-file bypass through symbolically linked directories. A written rule and one case set used by
every host prevents the next drift.

**Independent Test**: the shared case set runs against the Rust engine, the JS host and the Java
host and the Python wrapper (its profile); every host passes every case marked for its platform.

**Acceptance Scenarios**:

1. **Given** `-o dirlink/../in.fa` where `dirlink` links to a directory elsewhere, **When** each
   host checks the paths, **Then** each compares what the kernel resolves (the link target's
   parent), as the engine does.
2. **Given** an output that is a hard link to the input, **When** each host checks the paths,
   **Then** each refuses with `same-file` naming both roles, on Linux, macOS and Windows.
3. **Given** an input that is replaced between the path check and the open, **When** each host
   opens it, **Then** each refuses with `same-file` (contract FS-7), never reading the
   replacement.
4. **Given** an input that does not migrate, **When** each host runs `migrate` (profile
   `replace-only`), **Then** no temporary file is created and the output directory is untouched,
   even when it is read-only.

---

### User Story 4 - Windows behaves as specified and is tested (Priority: P2)

A Windows user gets the same same-file protection as on Unix: hard links and the opened input are
compared by file identity, not by canonical path, and CI proves it on every engine change.

**Why this priority**: the engine's Windows identity is the canonical path
(`crates/fair-bioheaders-tools/src/migrate/paths.rs:94-133`), which misses hard links and skips the opened-input recheck, while
the contract text claims the volume serial number and file index. No CI lane runs Windows.

**Independent Test**: the Windows CI lane runs the engine tests, including the `cfg(windows)`
same-file, hard-link, opened-input and read-only-target tests.

**Acceptance Scenarios**:

1. **Given** two hard links to one file on NTFS, **When** `check_paths` runs, **Then** it refuses
   them as `same-file`.
2. **Given** a change that touches only documentation, **When** CI runs, **Then** the Windows lane
   is skipped; **Given** a change to engine code, **Then** it runs and gates the merge.

---

### User Story 5 - The decided fixes land (Priority: P2)

David can read an out-of-memory message without matching a non-exhaustive variant; a Python user
passing `/dev/fd/<a huge number>` gets the same "not a descriptor" treatment as the engine; an
options object with tens of thousands of keys reads in a fraction of a second.

**Why this priority**: each is small, decided and user-visible.

**Independent Test**: one unit or integration test per item (FR-040 to FR-044).

**Acceptance Scenarios**:

1. **Given** `/dev/fd/` followed by 5,000 digits, **When** the Python wrapper resolves the output,
   **Then** it treats the path as an ordinary path (no `ValueError`), as the engine does.
2. **Given** an options object of 45,000 distinct keys, **When** it is read, **Then** the call takes
   well under a second (SC-008) and doubling the keys at most about doubles the time.

---

### User Story 6 - Each binding is reviewed as it moves (Priority: P3)

The maintainers treat the move as a bug hunt: each binding's move onto the layer is its own PR,
reviewed for correctness against the engine, with every finding fixed (including low ones) or
filed.

**Why this priority**: the move touches every binding's error paths, where past bugs were found.

**Independent Test**: each binding PR links its review and the disposition of each finding.

**Acceptance Scenarios**:

1. **Given** a binding PR, **When** it is ready to merge, **Then** its review findings are each
   fixed in the PR or filed as an issue named in the PR.

### Edge Cases

- An options document at exactly `metadata_bytes`, and one byte over: refused before room for it
  is reserved, never after it is read.
- Memory runs out while the error document itself is built: the failure keeps its code and reason
  and drops the document; when even the message does not fit, the message is cut to its first KiB
  (as `migrate_failure` does today).
- A stream whose first call succeeds and whose later calls run with less free memory: each later
  call's room comes from the parsed options, so a call either fits or is `FH_E_RANGE`.
- A symbolic link loop (more than 40 hops): an I/O error in every host, as in the engine.
- A dangling symbolic link as output: the file it names is the target; the link is kept.
- Two new names that differ only in case or Unicode normalisation (`New.fa`, `new.fa`): the same
  file on every OS (M13.1).
- A target directory that does not exist: compared as written; nothing is created.
- A read-only target: Unix replaces it through rename and keeps its mode bits; Windows keeps it and
  reports an I/O error (current engine behaviour, M13.1); every host matches its platform.
- A target with set-user-ID, set-group-ID or sticky bits: the new file never inherits them.
- An input that is a FIFO, a directory or a device: refused before any open that could block.
- A descriptor path (`/dev/stdout`, `/dev/fd/N`) as a `migrate` output: refused as not a regular
  file; as a strip output: written in place (profile "replace-or-in-place").
- A non-UTF-8 name (Linux) and an unpaired-surrogate name (Windows): kept exactly; never folded
  into another name; a host that cannot represent it exactly refuses it as `bad-options`.
- A Windows path on another volume, a UNC path, a path over 260 characters.

## Requirements *(mandatory)*

### Functional Requirements

**A. Shared binding layer**

- **FR-001**: One Rust layer MUST provide, for each operation in scope (Clarifications, Q1), the reading of
  options into engine values, the result document, the error document, and the mapping of every
  `migrate` and engine-options failure to a binding code and reason (other engine errors keep
  each binding's current mapping, contract BL-4). The C ABI, PyO3 and Wasm MUST call it and MUST NOT
  keep a second implementation of any of these.
- **FR-002**: Options MUST be read with the engine's own reader and limits (duplicate keys
  refused, `metadata_bytes`, node and depth limits), in every binding. This includes the Wasm
  engine options (`engine_new`), which used `serde_json` until PR-09 (see Findings F3).
- **FR-003**: Each usage error of an in-scope operation (`migrate`, engine options) MUST carry the same code (M6.5), pointer and message in every
  binding; the binding adds only its own transport (a return code, a Python exception, a Wasm
  failure).
- **FR-004**: Documents MUST be built once and written in the style the binding needs
  (`snake_case` or `camelCase`) by the same writer.
- **FR-005**: The layer MUST hold no binding-specific types (no PyO3, no C pointers, no Wasm
  memory), so each binding stays a thin adapter.
- **FR-006**: Messages that quote caller input (a pointer, a label, a ledger name) MUST be quoted
  the same way in every binding.

**B. Memory sizing and Wasm room**

- **FR-010**: Every Wasm export MUST reserve, before it allocates, room that is an upper bound of
  what the call allocates, and MUST fail with `FH_E_RANGE` when the room cannot be had. No export
  may trap for lack of memory.
- **FR-011**: Room MUST be computed by the shared layer from parsed values or exact counts, never
  from a scan of raw text that escapes, quoting or encoding can shrink.
- **FR-012**: A document MUST be sized by a counting pass of the writer that then writes it, and
  written into one buffer of exactly that size, allocated fallibly; no whole-document tree is
  needed to size it.
- **FR-013**: Reading untrusted text MUST be preceded by room bounded per byte of the text and per
  node, with the node count bounded by the reader's node limit and by the `[`, `,` and `:` of the
  very text it reads (every value but the first follows one, and an escape can hide one only
  inside a string, where it separates nothing), so the bound holds for any text. *Amended in
  PR-08*: the length alone refused calls that fit before.
- **FR-014**: A measuring oracle MUST check, in tests, that the reserved room is at least the peak
  allocation of the call, for every parity case and every sweep step, and MUST fail the build when
  it is not. The rooms the engine reserves itself count as room (marked by the engine
  through a test-only hook), as does a buffer the engine grew fallibly, for its own bytes and
  no more (marked likewise, *amended in PR-11*), what a call allocates before its first reservation is measured, an
  excess is recorded when it happens, and a probe that refuses
  each allocation past the proven room in turn tells an infallible block (a trap: a real miss)
  from a fallible one (`FH_E_RANGE`). Known violations are listed in a baseline that may only
  shrink (research R-01). The oracle is test-only: the release module built with
  `-Zlocation-detail=none` MUST be byte-identical with and without the oracle's code (identical
  code section; only panic `Location` line numbers may differ), and MUST export no
  `fh_test_room_*` function.
- **FR-015**: Each value cloned per entry or per change (a ledger source name, a label, a pointer)
  MUST be counted once per copy.
- **FR-016**: A stream's later calls MUST reserve room computed from the values the first call
  parsed (the current `later_options_room` rule), through the shared layer.
- **FR-017**: Where the C ABI or PyO3 applies a document size limit, it MUST use the same sizing
  to refuse a document over it before building it, so all bindings refuse the same inputs as too
  large.
- **FR-018**: Every engine-side room or memory estimate that counts the zeros a number's
  exponent expands to MUST count exactly the zeros `Number::canonical` writes (the rule of
  `Number::canonical_zeros`), including at the 1,000-digit edge (`9e999`, `8e999`, `9.99e997`,
  `9e-1000`); no estimate may judge a number "not expanded" that `canonical` expands (Findings
  F14).

**C. Host file safety**

- **FR-020**: A written host file-safety specification MUST define, for the "replace-only"
  profile (`migrate`) and the "replace-or-in-place" profile (strip, combine): atomic
  write through a temporary file beside the target and a rename; the temporary file's name, mode
  bits and clean-up; same-file detection; lazy temporary-file creation (`replace-only`) and the released eager
  creation and clean-up (`replace-or-in-place`); the recheck of the input
  against the opened handle; refusal of FIFO, directory and other non-regular inputs and targets;
  read-only targets; names that are not valid Unicode; and Windows behaviour.
- **FR-021**: Same-file detection MUST compare existing files by file identity (device and inode
  on Unix; volume serial number and file index on Windows), following symbolic links and resolving
  `..` as the kernel does (never lexically), so hard links, symbolic links and
  symbolic-directory/`..` paths are caught; new paths by their resolved parent's identity and their
  folded name (M13.1).
- **FR-022**: For the `replace-only` profile (`migrate`), the temporary file MUST be created only
  once output is known to be written (after pass 1 says the input migrates), so an input that does
  not migrate creates nothing. The `replace-or-in-place` profile keeps its released behaviour: the
  temporary file is created before writing and deleted on any failure (contract FS-4).
- **FR-023**: After opening the input, each host MUST compare the opened handle's identity with
  the identity the path check saw (a difference is `same-file`, contract FS-7), and before the
  commit MUST check that the output is not now the opened input; where a platform gives no handle identity (the JDK), the specification MUST state
  the weaker check used and its remaining window.
- **FR-024**: The specification MUST state, per platform, what stays racy (another process
  replacing a path between a check and the open or rename that follows).
- **FR-025**: A shared case set MUST encode each rule as data: the file-system setup, the call,
  and the expected outcome (result class, roles named, file system afterwards), with platform and
  kind tags (the schema's list, `contracts/file-safety-cases.schema.json`: at least `unix`,
  `linux`, `macos`, `windows`, `non-utf8`, `windows-surrogate`, `needs-symlink-privilege`, `race`,
  `root-skips`, `unicode-version-sensitive`). Message text is not compared.
- **FR-026**: The Rust engine, the JS host and the Java host, and the Python wrapper for its profile,
  MUST run the shared case set in CI and pass every case tagged for their platform.
- **FR-027**: The case set MUST include at least: hard link; symbolic link; dangling final link;
  link loop; `dirlink/..` for an existing and for a new target; case and normalisation variants of
  a new name; two non-UTF-8 names that differ only in invalid bytes; FIFO, directory and device as
  input and as target; read-only target; read-only directory with a migrating and a non-migrating
  input; target with set-user-ID bits; input replaced between check and open; input replaced between the passes (`input-changed`);
  output made into the
  input before commit; a failed commit leaving the target unchanged and no temporary file.
- **FR-028**: Host names MUST be handled as the platform gives them (Q5): a name a host
  cannot represent exactly is `bad-options`, never compared after lossy decoding.
- **FR-029**: Released strip and combine behaviour MUST NOT change except for the listed bug fixes
  (Q3).

**D. Windows**

- **FR-030**: On Windows the engine MUST use the `same-file` crate (`cfg(windows)` only) for file
  identity in `check_paths`, in the opened-input recheck, and in strip and combine's `same_file`
  (`crates/fair-bioheaders-tools/src/strip.rs:1318-1330`, today canonical paths, then equal size
  and times); the canonical-path
  fallback MUST remain only for targets that are neither Unix nor Windows, and on Windows for a
  file that cannot be opened to read its index.
- **FR-031**: The engine MUST stay `#![forbid(unsafe_code)]`; the new dependency MUST pass
  `cargo-deny`, its supply-chain status MUST be recorded from the supplemental (non-gating)
  `cargo-vet` lane, and it MUST NOT appear in non-Windows builds (checked with
  `cargo tree --target x86_64-unknown-linux-gnu`; the lockfiles list every target's packages, so
  they cannot show it).
- **FR-032**: CI MUST run the engine tests on a Windows runner when, and only when, engine code
  changes (`crates/` other than host-only paths, `Cargo.*`, the workflow itself), and the lane
  MUST gate the merge through `rust-ok`.
- **FR-035**: CI MUST run the shared file-safety case set under Node and Java on a Windows
  runner when, and only when, host file-safety code, the cases or their runners change, and the
  lane MUST gate the merge through `wasm-ok` (Q2).
- **FR-033**: The engine MUST have `cfg(windows)` tests for: hard links refused as `same-file`;
  the opened-input recheck; a read-only target kept; case-variant new names; an unpaired-surrogate
  name kept exactly.
- **FR-034**: `contracts/migrate.md` MUST say one thing about Windows identity, the D1 rule,
  wherever it is stated (on `main`: the canonical path at lines 1209-1215,
  `GetFileInformationByHandle` at line 1241, and the volume serial and file index at lines 1409
  and 1734), and the T054a item 8 notes in `specs/020-spec-v1-support/tasks.md` (lines 307-313
  and 365-368) MUST record the gap as closed by D1.

**E. Decided fixes**

- **FR-040**: `MigrateError::out_of_memory_message()` MUST return `Some` with an `OutOfMemory`
  error's message and `None` otherwise; it MUST be documented and covered by a test.
- **FR-041**: Bindings MUST use the accessor rather than matching the variant's fields (today
  only Wasm reads the message from the fields; the C ABI and PyO3 format the error with
  `Display`, and take the accessor when they move onto `binding::failure`).
- **FR-042**: The Python `_descriptor_number` MUST return the same answer as the engine's
  `descriptor_number` for every path: `None` for a number past `u32::MAX`, for an empty number,
  and for a non-ASCII-digit string; it MUST never raise.
- **FR-043**: The cause of the ~2 s per call for ~45,000-key options MUST be identified and
  fixed. The leading suspect is the JSON reader's duplicate-key check, a linear scan per key
  (`crates/fair-bioheaders-tools/src/json.rs:343`, `items.iter().any(...)`, quadratic in the number
  of keys), while the YAML reader already uses one hash lookup per key
  (`crates/fair-bioheaders-tools/src/yaml.rs:798`, `keys.insert`; its linearity test
  `duplicate_key_check_is_linear` is at `yaml.rs:1964`). The fix MUST keep which key is
  reported and the reported position.
- **FR-044**: Every other quadratic step found on the same path (object member lookup in options,
  merge, or document writing) MUST be fixed or recorded with its measured cost.

**F. Compatibility and process**

- **FR-050**: No public behaviour of a `core-v0.10.0` API may change without a deprecation path;
  bug fixes listed in this specification are the only intended behaviour changes, each named in
  `crates/CHANGELOG.md`.
- **FR-051**: The C ABI MUST stay 0.8-compatible unless the plan justifies a bump and follows
  `release/ENGINE-RELEASE.md` "Changing the ABI".
- **FR-052**: The Wasm interface MAY move to 0.13 (see Clarifications); the JS and Java hosts and
  `specs/017-wasm-core/contracts/wasm-interface.md` MUST move with it in the same PR.
- **FR-053**: All crates MUST build with Rust 1.85 (the workspace MSRV).
- **FR-054**: The parity corpus MUST stay Wasm == native, byte for byte, for every case.
- **FR-055**: Each binding MUST move onto the layer in its own PR, reviewed as a bug hunt
  (User Story 6), one PR at a time.
- **FR-056**: The phase MUST merge before P13 (the 0.11.0 release) starts.

### Key Entities

- **Binding layer**: the Rust code shared by the C ABI, PyO3 and Wasm; it reads options, builds
  documents, maps failures and sizes memory.
- **Options document**: an operation's JSON options (for `migrate`, M2: `operations`, `edits`,
  `ledger`, `check_only`, `label`), and the engine options (`profile`, `limits`, `raise_limits`,
  `draft_lanes`).
- **Result document / error document**: the JSON a call returns (for `migrate`, M9 and M9.2), in
  one of two key styles.
- **Room**: the bytes a Wasm call reserves before it allocates; an upper bound of its allocation.
- **Measuring oracle** (the "room oracle" of research R-01): a test-only allocator wrapper that records a call's peak allocation for
  comparison with its room, counts the engine's own reserve-and-release rooms as room, and probes
  each allocation past the proven room to tell an infallible block from a fallible one.
- **File-safety profile**: a named set of write rules ("replace-only", "replace-or-in-place").
- **File-safety case**: one data entry: platform tags, file-system setup, call, expected outcome.
- **File identity**: device and inode (Unix) or volume serial number and file index (Windows).

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: No Wasm export traps at any free-memory step in the sweep suites (all eleven JS parts
  and the Java sweeps, plus new sweeps for every export moved onto the layer): every step gives the
  result or `FH_E_RANGE`.
- **SC-002**: For every parity case and every sweep step, the measuring oracle finds the reserved
  room at least the measured peak (0 violations). Until PR-11 a violation may be listed in the
  baseline; by PR-11 the baseline has no entries at all, fallible ones included (each removed by
  fixing the allocation, by a room that covers the buffer, or by marking a fallible growth as its
  own room with a small room kept after it: research R-01 "Amended in PR-11"). The Node and Java
  harnesses require the empty baseline from then on.
- **SC-003**: The P12 review cases of rounds 1 to 4 (ledger option and entry room; a long ledger
  source name cloned per entry; `\u`-escaped delimiters and the later-call room; a long-source-text
  number in later calls) each have an oracle regression case (PR-02) that passes on the shared
  layer with 0 violations, and PR-02 records that each reports a violation when the P12 fix it
  guards is reverted locally. Round 5 (the `9e999` edge numbers; P12 fix a786d8b, the exact
  `Number::canonical_zeros` rule in `text_bytes_bound`) cannot be shown through migrate's later
  calls: the options reader refuses `9e999`, `8e999` and `9.99e997` as not finite, and `9e-1000`
  was already counted correctly. Its oracle case moves to PR-10, next to F14: once combine's
  room counts zeros with `canonical_zeros` (FR-018), a combine of the edge numbers passes with 0
  violations. (PR-10 found that combine cannot show it either: such numbers are over binary64 and
  are refused (R13) before the count. The engine's unit test of FR-018 is its guard; research R-16.)
- **SC-004**: The parity corpus (44,607 cases on `main` after P12, plus any added) is Wasm == native
  for 100% of cases.
- **SC-005**: Hand-written room estimates in the bindings fall to zero: no binding computes room
  from raw text or keeps its own per-export constant (the shared layer holds the only sizing code).
- **SC-006**: Options reading, document building and error mapping each exist once (for the
  operations in scope): the quickstart step 8 search finds no options parser, document builder or
  error-code match left in the three binding crates, and each move's review confirms it.
- **SC-007**: The case set holds at least 40 cases. Every runner runs every case applicable to
  it (its profile, every tag true on its platform) and passes it, with 0 applicable cases skipped:
  the engine on Linux, macOS and Windows; the JS and Java hosts on Linux and Windows (Q2; the
  host CI runs no macOS lane); the Python wrapper on Linux.
- **SC-008**: Reading an options object of 45,000 distinct keys takes under 0.2 s on the CI Linux
  runner (from ~2 s), and 90,000 keys take at most 2.5 times as long as 45,000.
- **SC-009**: `_descriptor_number` agrees with the engine on a table of at least 20 paths, including
  numbers of 10, 11 and 5,000 digits, and never raises.
- **SC-010**: The Windows engine lane runs on 100% of engine-code changes and on 0% of
  documentation-only changes (FR-032); the Windows host lane runs on 100% of changes to host
  file-safety code, the cases or their runners and on 0% of documentation-only changes (FR-035).
- **SC-011**: `contracts/migrate.md` has one statement of the Windows identity rule (0
  contradictions in a search for "Windows" near "identity").
- **SC-012**: Each binding's move PR records its review and the disposition of 100% of findings.
- **SC-013**: No new compiler, clippy or `cargo-deny` warnings; MSRV 1.85 build passes.
- **SC-014**: Combine's room charges at least the zeros `canonical` writes for each of the P12
  round-5 edge numbers (`9e999`, `8e999`, `-9.9e998`, `9e998`, `-8e999`, `9.99e997`, `9e-1000`,
  `-9e-999`): 0 under-counts in the engine test of FR-018.

## Assumptions

- P12 (`v1-p12-wasm`, Wasm 0.12 with `migrate`) merged to `main` as Tools#389 (merge commit
  `9bb3d5b`), and this phase starts from that `main`.
- The whole phase (PR-01 to PR-22) lands before the 0.11.0 engine release (maintainer decision
  A, 2026-12-24); FR-056 stands as written.
- `migrate`, C ABI 0.8 and Wasm 0.11/0.12 are unreleased, so their internals and, where needed,
  their document bytes may change before 0.11.0 (with CHANGELOG notes).
- The measuring oracle runs inside the Wasm module's own allocator (research R-01): a native
  allocator measures other sizes (64-bit pointers and lengths, another allocator's overheads), so
  it serves only as a fast pre-check, never as the gate.
- GitHub-hosted Windows runners can create hard links and, with developer mode or the runner's
  privileges, symbolic links; cases that need symbolic-link privilege carry a tag.
- The `same-file` crate supports Rust 1.85 and its licence passes `deny.toml`.
- Engine behaviour is the reference for every case; where a host cannot match it (the JDK has no
  `fstat` of a channel), the specification states the difference rather than hiding it.

## Findings while reading the code (not fixed here)

These were noticed while grounding this specification. They are inputs to the bug hunt (User
Story 6), not decisions. Paths are relative to the repository root and lines are as of `main` at
`9bb3d5b` (P12 merged, Tools#389). Short names: `strip.rs`, `combine.rs`, `json.rs`, `yaml.rs`
and `value.rs` are under `crates/fair-bioheaders-tools/src/`; `__init__.py` is
`crates/fair-bioheaders-tools-python/python/fair_bioheaders_tools/__init__.py`.

- **F1** Mode bits: the migrate engine copies only `0o777`
  (`crates/fair-bioheaders-tools/src/migrate/paths.rs:522-523`), Java uses `PosixFilePermission`
  (no set-user-ID bits), and P12 fixed the JS host to copy `0o777` too
  (`crates/fair-bioheaders-tools-wasm/js/index.js:2144`; it copied `0o7777` before P12 review
  round 4). The engine's strip and combine writers still copy the full permissions
  (`strip.rs:1178`, `combine.rs:1853`), and so does the Python wrapper (`__init__.py:963`,
  `stat.S_IMODE`), so their outputs can inherit set-user-ID, set-group-ID or sticky bits. This
  phase fixes strip, combine and the Python wrapper (and the case set pins the rule for every
  host).
- **F2** JSON duplicate-key check is quadratic (`json.rs:343`), the likely cause of D6.
- **F3** (fixed in PR-09) Wasm `engine_new` read its options with `serde_json`
  (`crates/fair-bioheaders-tools-wasm/src/api.rs:236`), which kept the last of duplicate keys
  instead of refusing them, and reserved no room before reading.
- **F4** Engine Windows identity is the canonical path, and the opened-input recheck is skipped
  (`opened_identity` returns `None`, `crates/fair-bioheaders-tools/src/migrate/paths.rs:121-133`),
  while `migrate.md` says it uses `GetFileInformationByHandle` (line 1241). Java on Windows
  compares by `Files.isSameFile` (volume serial and file index), so Java already catches hard
  links that the engine misses.
- **F5** Java's commit-time "output is now the input" check returns early on Windows (`fileKey`
  is null;
  `crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhEngine.java:655`),
  while the JS host still compares `dev`/`ino` there.
- **F6** When a target's directory does not exist, JS
  (`crates/fair-bioheaders-tools-wasm/js/index.js:2000, 2007`, `path.resolve`) and Java
  (`crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhMigratePaths.java:123, 130`,
  `normalize()`) collapse `..` lexically, while the engine compares the path as written; hosts can
  report `same-file` where the engine does not (a false refusal, not a bypass).
- **F7** The temporary-name alphabets differ: engine lower-case and digits
  (`crates/fair-bioheaders-tools/src/migrate/paths.rs` `random_suffix`), JS and Java mixed case.
  Harmless, but the specification should state one.
- **F8** `_descriptor_number` (`__init__.py:894-897`) also calls `path.startswith(prefix)` with a
  `str` prefix; a `PathLike` whose `__fspath__` returns `bytes` reaches it from line 1156 and
  raises `TypeError`.
- **F9** Name folding uses each platform's Unicode tables (Rust `std`, Node ICU, the JDK); their
  Unicode versions can differ, so new-name collisions can differ for recently added characters.
  The case set should pin a few cases that show it.
- **F10** Strip and combine's Windows same-file test (`strip.rs:1318-1330`) treats two distinct
  regular files with equal size, modification time and creation time as the same file (a copy
  that keeps its times is refused). It catches hard links only through that heuristic. D1
  should replace it with the file identity (FR-030).
- **F11** The engine's `migrate_path` opens the input before checking its kind
  (`crates/fair-bioheaders-tools/src/migrate/file.rs:1666`, `File::open`, then `is_dir` at
  line 1675), so a FIFO with no writer blocks the call; the JS and Java hosts refuse a
  non-regular input from `stat` before opening it.
- **F12** An input replaced between the path check and the open is `same-file` in the engine
  (`crates/fair-bioheaders-tools/src/migrate/file.rs:1678-1687`) but `bad-options` in JS
  (`crates/fair-bioheaders-tools-wasm/js/index.js:1367-1369`) and Java
  (`crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhEngine.java:694-702`).
  The file-safety contract takes the engine's class (FS-7).
- **F13** `AtomicOutput` puts the whole target name into the temporary name
  (`crates/fair-bioheaders-tools/src/migrate/paths.rs:411-415`), so a valid target name of more
  than 237 bytes makes the temporary name exceed `NAME_MAX`; strip's `temporary_beside` already
  cuts it (`strip.rs:1341-1354`).
- **F14** The engine's `pub(crate)` `Number::expanded_digits` (`value.rs:772-806`) has the
  off-by-one that P12 review round 5 fixed in `Number::text_bytes_bound` through
  `Number::canonical_zeros` (`value.rs:840`): it counts the mantissa's digits from its bits, at
  most one too many, so a number at the 1,000-digit edge such as `9e999` (2 + 999 > 1,000) is
  judged "not expanded" and counted as 0 zeros, although `canonical` writes its 999 zeros
  (1,000 digits). Combine's room uses it (`combine.rs:615` in `record_size`, `combine.rs:643` in
  `count_nodes`), so a combine call can reserve less than it uses at that edge; the test at
  `combine.rs:3683-3687` compares against `expanded_digits` itself and so cannot see it. P12 left
  it for this phase because combine's reservation sweeps assert exact edges (Tools#389).
- **F15** (PR-14) `check_paths` resolves `/dev/stdout` to its link's text. When standard output is
  a pipe that text (`pipe:[N]`) names no file, so the check takes it for a new path and accepts
  it; `AtomicOutput::create` then fails with an I/O error. FS-3 says `bad-options`.
- **F16** (PR-14) Strip and combine's `resolve_symlinks` refuses 40 links in a row; FS-1 and
  `check_paths` allow 40, as Linux does, and refuse the 41st.
- **F17** (PR-13 review) `AtomicOutput::write_all` that failed (a full disk) leaves the value
  usable: a host that then commits renames an incomplete file over the target. FS-6 needs the
  commit to be refused.
