# Feature Specification: Engine and host support for specification v1.0.0 (FHR 3.0, FHP 2.0, FHGFF3 2.0)

**Feature Branch**: `020-spec-v1-support`

**Created**: 2026-12-20

**Status**: Draft (planning only; nothing here is implemented)

**Input**: Tracking issue
[FAIR-bioHeaders-Specification#330](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/330)
(items 1 to 11, "toolkit 1.0", the release order) and the draft specification PR
[FAIR-bioHeaders-Specification#331](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/pull/331)
(first read at `69c31ea`, re-pinned to the revised head `6c89838`: `specs/016-next-major-contracts/`,
`docs/SCHEMA-CHANGES-v1.0.md`, `docs/SCHEMA-VERSIONS.md` V8, `docs/FORMAT.md` R11/R14, 470
conformance vectors and `conformance/toolkit-pin.json`), including Adam's rulings of 2026-12-20
(see [Specification revision](#specification-revision-resolved-at-6c89838)).
Re-pin (2026-12-22): the prepared bundle moved from `6c89838` (470 vectors) to `896341a` (478
vectors), which adds the trailing-line-feed guard `"not": {"pattern": "\n"}` beside every
`$`-anchored v1.0.0 string pattern (tasks.md T028a).

## Scope

The Rust engine in this repository (`crates/`) learns the v1.0.0 contracts, the rules keyed to
the stated `schemaVersion`, rule V8 and a `migrate` operation, and exposes them through the C
ABI, PyO3 and the Wasm interface. The hosts (Tools-Python, Tools-JavaScript, Tools-Java,
gff3-validator) take the new engine without growing their own 3.0 logic. The plan also drafts
what "toolkit 1.0" promises and the order of the engine, toolkit and specification releases.

Out of scope: the schema bytes and rule text (#331), the FHGM carrier decision (C1 on #330), FHT
(stays `"1.0"`), new JSON-LD or microdata forms, and the Python retirement steps (Tools#215,
Tools#266, Tools-Python#50), which stay David's lanes. This feature neither needs nor blocks them.

## Specification revision (resolved at `6c89838`)

Rulings (Adam, 2026-12-20) after a review of #331, carried by its revised head `6c89838`
(2026-12-21) together with the re-review fixes. This feature is planned against that head:

1. `taxon.uri` also accepts the `https` OBO PURL
   (`https://purl.obolibrary.org/obo/NCBITaxon_<id>`) and NCBI Datasets
   (`https://www.ncbi.nlm.nih.gov/datasets/taxonomy/<id>/`).
2. R14 links are ASCII-only in 3.0: the pattern admits printable ASCII only (non-ASCII must be
   percent-encoded), and the first authority character of an `http`/`https`/`ftp` URL must not
   be one of `/?#:@`. The pattern stays lookaround-free, and the family converges on it.
   At `6c89838` the new majors also avoid a bare `.` and `\S` (the non-blank class instead), so
   no pattern depends on ECMA-262 versus Python `.`/`\s` differences.
3. Non-blank also applies to string list items and to the legacy FHR `assemblySoftware` string.
4. R11 as an error applies only to FH header lines (`;~`), is keyed on the header type that
   V1–V8 select, compares the stated version numerically (MAJOR, then MINOR), and stays a warning
   when the stated version cannot be read. It is a rule on the raw line: any `>` or `@` byte
   counts, including YAML syntax (a folded block scalar `>`) and YAML comments.
5. The LinkML models carry the constraints where they can express them (no engine impact).
6. #331 stays on its branch. Toolkit support is developed against a pinned specification
   commit; the specification merge and tag and the engine release then happen close together.
7. The Specification's toolkit pin now lists v1.0.0 under `unsupportedReleases` (the pinned
   0.12.0 must report every v1.0.0 citation as unsupported) and keeps one v1.0.0 known gap,
   `fasta-schema-raw-main-version-3-0`.

## Clarifications

### Session 2026-12-20 (planning)

- Q: Where does 3.0 logic live? → A: Only in the Rust engine. Hosts send every record the
  engine selects under v1.0.0 or V8 to the engine and never re-implement a v1.0.0 constraint,
  V8 or R11-as-error. A host-native path that cannot delegate fails closed with an explicit
  "needs the shared engine" error, never with a V4 or a 2.x verdict (research R-08).
- Q: How are the new constraints checked? → A: By JSON Schema over the bundled v1.0.0 bytes
  wherever the contract expresses them (non-blank, `minItems`, required author `name`,
  `taxon.uri` forms, ORCID/ROR by `nameType`, the R14 link pattern, FHR `schema` pattern,
  canonical checksum, `schemaVersion` enum). Native code is used only for what is not a schema
  keyword: V8 selection, R11 keyed to the stated version, the FHGFF3 `##species` comparison and
  removing duplicate diagnostics (research R-02, R-04).
- Q: Which regex engine? → A: Schema `pattern` keywords keep running on `regress` (ECMA-262,
  `u` flag), as decision 9 (Specification#296) fixed. The Rust `regex` crate is not used for
  contract patterns. Every new pattern is lookaround-free, so it would also compile in `regex`
  (with `\uXXXX` rewritten to `\x{XXXX}`) and RE2. Native checks use explicit character
  predicates, never `str::trim`/`char::is_whitespace`, which differ from the schema's class on
  U+FEFF and U+001C–U+001F (research R-03).
- Q: What does raw-main select? → A: From the engine release that registers v1.0.0, raw-main
  (V1) and V5 select v1.0.0, and V8 sends earlier-major raw-main/V5 records to v0.8.0 with a
  deprecation warning. Both switch in one PR, never one without the other (research R-05).
- Q: R11 as an error? → A: Keyed on the header type selection reports and the `schemaVersion`
  the record states, compared numerically (FHR ≥ 3.0, FHP ≥ 2.0), on FH header lines of FASTA
  only, whatever release the selection picked. A new append-only diagnostic code carries the
  error; the warning code stays for earlier and unreadable versions (research R-06).
- Q: `taxon.uri` forms? → A: Whatever the bundled v1.0.0 bytes say; the engine has no list of
  its own for validation. The only native use is the FHGFF3 `##species` comparison, which takes
  the NCBI taxid from every NCBI form and skips ITIS (research R-07). Superseded for ITIS by
  T026b (Tools#362): ITIS TSNs are compared with each other, and ITIS next to NCBI is reported
  as not directly comparable.
- Q: Migrate? → A: An engine operation `migrate` (FHR 2.x → 3.0, FHP/FHGFF3 1.x → 2.0) with a
  host CLI `bioheaders migrate`. It changes only what it can decide from the record (schema URL,
  `schemaVersion`, R11 escaping, the checksum, listed normalizations, and parent checksums from
  a migration ledger), takes user values as explicit JSON Patch operations, never invents
  metadata, refuses a file whose checksum does not verify, and exits 3 when user input is still
  needed. Parents are migrated before the files derived from them (research R-09, R-10).
- Q: Versions? → A: Engine 0.11.0 (C ABI 0.8, Wasm interface 0.12) is the first release that
  registers v1.0.0, cut from the v1.0.0 tag right after it; engine and toolkit 1.0.0 follow with
  the stability promise once the hosts are updated (research R-11, R-12; confirmed 2026-12-21).

### Session 2026-12-21 (maintainer answers, Adam)

Answers to the twelve open questions of the first draft of [plan.md](plan.md#decisions):

- Q: Tools-Python backend for v1.0.0? → A: The engine becomes the required, default backend.
  **Pending David**: he asked to confirm it on Specification#331.
- Q: Engine versions? → A: 0.11.0 now for v1.0.0 support; 1.0.0 after the hosts are updated.
- Q: What is "toolkit 1.0"? → A: The engine and `fair-bioheaders` together. Tools-JavaScript
  and Tools-Java keep their own version numbers.
- Q: The stability promise (research R-12)? → A: Accepted as drafted.
- Q: Default profile? → A: A new `family-1` default profile; existing profiles keep their bytes.
- Q: Migrate normalizations? → A: Keep the identifiers.org leading-zero normalization. The
  `http` → `https` rule was dropped later on 2026-12-21: no valid source can hold `http`. Do
  not move a non-FAIR-bioHeaders FHR `schema` value into `relatedLink`: it is reported as
  needs-input instead.
- Q: v1.0.0 schema copies in Tools-Python? → A: Yes, Tools-Python ships them (data for pin
  audit and release checks; the engine validates).
- Q: gff3-validator? → A: A direct engine dependency, as a follow-up after the toolkit release.
- Q: The toolkit pin swap? → A: Its own Specification PR after the release.
- Q: A standalone Rust CLI? → A: Not now.
- Q: FHGM carrier C1? → A: With David, on #330.
- Q: Migrating FHR 1 records? → A: Out of scope.

## User scenarios and testing

### User story 1: a 3.0 record is checked against the v1.0.0 contract (P1)

A producer validates an FHR 3.0 (FHP 2.0, FHGFF3 2.0) FASTA, GFA or GFF3 file or metadata with
any host and gets the outcome the specification's conformance manifest records.

**Independent test**: the engine conformance test runs every vector of the pinned #331 commit
and agrees with the manifest's outcome and warning expectation, with no known gaps.

**Acceptance scenarios**:

1. **Given** a valid FHR 3.0 file citing `https://w3id.org/fair-bioheaders/fhr/v1.0.0`,
   **then** it is valid; selection reports release `v1.0.0`, rule `V3`.
2. **Given** a record with a blank `genome`, a blank list item, an empty `metadataAuthor`, a
   nameless author, a missing or unlisted `taxon.uri`, an ORCID iD on an `Organizational`
   author, a `javascript:` or non-ASCII link, a non-FAIR-bioHeaders FHR `schema` or a
   non-canonical checksum, **then** it is invalid with one error per violation, at the field's
   JSON Pointer.
3. **Given** `taxon.uri` `https://purl.obolibrary.org/obo/NCBITaxon_9606` or
   `https://www.ncbi.nlm.nih.gov/datasets/taxonomy/9606/`, **then** the record is valid.

### User story 2: existing records keep their outcome (P1)

**Acceptance scenarios**:

1. **Given** a record citing raw-main (or for FHR a V5 value) and stating FHR `"2.0"`/`"2.1"`
   or FHP/FHGFF3 `"1.0"`–`"1.2"`, **then** it is checked against v0.8.0, its outcome is the
   v0.8.0 outcome, selection reports rule `V8`, and a `V8.earlier-major` warning names the two
   fixes.
2. **Given** raw-main with `"2.5"` or `"3.1"`, **then** V8 does not apply and the v1.0.0 schema
   rejects it.
3. **Given** every released vector (the v0.6.0 corpus, the `34bbe21a` corpus, the reader-policy
   crosswalk), **then** the outcome is unchanged.

### User story 3: rules keyed to the stated version (P1)

**Acceptance scenarios**:

1. **Given** an FHR 3.0 or FHP 2.0 FASTA file with a raw `>` or `@` on an FH header line,
   **then** it is invalid with `R11.raw-record-marker` (error) at that line. The same holds for
   a `>` or `@` in YAML syntax on that line (a folded block scalar `key: >`) or in a YAML comment.
2. **Given** the same bytes stating FHR `"2.1"`, a version that cannot be read, or a header
   whose YAML does not load, **then** the `R11.record-marker` warning is reported instead.
3. **Given** a raw `>` on an ordinary `;` comment line, or in GFA or GFF3, **then** R11 does not
   make the file invalid.

### User story 4: a producer migrates 2.x files (P2)

**Acceptance scenarios**:

1. **Given** a valid FHR 2.1 FASTA file whose only differences from 3.0 are the citation and a
   raw `>` in a value, **when** `bioheaders migrate in.fa -o out.fa` runs, **then** `out.fa`
   cites v1.0.0, states `'3.0'`, escapes the `>`, has a recomputed checksum, is valid FHR 3.0,
   its payload is byte-identical, and the exit status is 0.
2. **Given** a 2.1 record without `taxon.uri`, **then** nothing is written, the exit status is 3,
   and the report names `/taxon/uri` with the `--set` option that would supply it; rerunning
   with `--set /taxon/uri=https://identifiers.org/taxonomy:9606` succeeds.
3. **Given** a file whose checksum does not verify, **then** migrate refuses (exit 1) and does
   not stamp a new checksum over changed bytes.
4. **Given** a record already at the new major, **then** migrate writes nothing new and exits 0.
5. **Given** an FHR genome migrated with `--ledger ledger.json`, and then an FHP file derived
   from it migrated with `--ledger ledger.json`, **then** the FHP file's `derivedFrom[].checksum`
   for that genome is the genome's new checksum and the change is listed. Without a ledger the
   entry is left unchanged and reported as a warning.

### User story 5: every host agrees (P2)

**Acceptance scenarios**:

1. **Given** the v1.0.0 vectors, **then** Tools-Python, Tools-JavaScript and Tools-Java give
   the manifest outcome through the engine (PyO3 or Wasm), and the specification's
   pinned-toolkit job passes after the pin moves and the `v1.0.0` known gaps are removed.
2. **Given** a host whose own (pre-engine) reader is selected explicitly, **when** a record
   selects v1.0.0 or V8, **then** it fails with "needs the shared engine", not a 2.x verdict.

### Edge cases

- `schemaVersion` absent, a number, or not `"M.N"`: no V8; R11 stays a warning; the selected
  schema decides the rest.
- A v1.0.0 URL with `"2.1"`: V3 selects v1.0.0, which rejects it; V8 never applies to versioned
  URLs. R11 for that record is keyed on `"2.1"`: a warning.
- `"10.0"` and `"3.10"` compare numerically (10 > 3; 3.10 ≥ 3.0), never as strings.
- Raw-main with the number 1: V6 (FHR 1), as today; V6 takes precedence over V8.
- FHT records: unchanged; FHT 1.0 is carried by v1.0.0 as by v0.7.0 and v0.8.0.
- FHGM checks on an FHGFF3 2.0 carrier: whatever the bundled FHGM 0.1 contract says (carriers
  1.1 and 1.2); the model layer is not run until C1 is decided.
- A consumer profile without v1.0.0 (`test-narrow`): raw-main keeps its old current release;
  V8 only applies when the profile's current major is newer than the stated one.
- Microdata and JSON-LD inputs: selection, V8 and schema checks apply as for YAML; R11 does not.
- A non-canonical checksum in a 3.0 record: one diagnostic (`R4.non-canonical-checksum`).
- A disallowed or non-ASCII link in a 3.0 record: one schema error, no R14 warning on top.

## Requirements

### Engine: contracts and selection

- **FR-001**: The bundle carries the v1.0.0 FHR 3.0, FHP 2.0 and FHGFF3 2.0 bytes, digest-pinned
  and refreshed from a Specification checkout (commit or tag), not from the Python-owned
  `bioheaders/schemas/` copies; the v1.0.0 row and a per-file contract version table come from
  the Specification's `schemas/versions.json`.
- **FR-002**: Development builds bundle the pinned #331 commit and mark v1.0.0 as prepared
  (`preRelease`); no engine release is cut from a prepared bundle. The release bundle is
  refreshed from the v1.0.0 tag, and a test checks its bytes against the pinned commit's.
- **FR-003**: A new default consumer profile has `currentRelease` v1.0.0 and lists v1.0.0; the
  existing `python` and `test-narrow` profiles keep their bytes.
- **FR-004**: Rule V8 for FHR, FHP and FHGFF3 raw-main (both repository names) and FHR V5 values:
  a `schemaVersion` string `"M.N"` with M below the major of the profile's current contract for
  the type selects the latest profile release whose contract for that type is `M.K` with
  K ≥ N, skipping prepared releases; rule string `"V8"`; warning `V8.earlier-major` at
  `/schema` with the specification's wording.
- **FR-005**: V1 and V5 move to v1.0.0 in the same change as FR-004.

### Engine: checks

- **FR-006**: The v1.0.0 constraints are evaluated by JSON Schema over the bundled bytes, in the
  engine's existing message style, one diagnostic per violation at the instance's JSON Pointer,
  including `if`/`then` (ORCID/ROR by `nameType`), `minItems`, `minLength` with the non-blank
  pattern, and `required`.
- **FR-007**: R11: a raw `>`/`@` byte anywhere on an FH header line (`;~`) of a FASTA file,
  values, YAML syntax and comments alike, is an error
  (`R11.raw-record-marker`, new code) when the selected header type is FHR and the stated
  version is ≥ 3.0, or FHP and ≥ 2.0, compared numerically; otherwise, including an unreadable
  version or a record that does not load, the existing `R11.record-marker` warning.
- **FR-008**: R14: when the selected contract carries the link pattern on a field, the R14
  warning is not emitted for that field (the schema error stands alone); earlier contracts keep
  the warning.
- **FR-009**: R4: a non-canonical checksum under a contract whose checksum pattern rejects it is
  reported once, as `R4.non-canonical-checksum`.
- **FR-010**: R15: the minor gate (`R15.extension-not-in-version`) is not reported for contracts
  that accept a single minor; extension fields are allowed in every 3.0/2.0 record.
- **FR-011**: FHGFF3 `##species`: the NCBI taxid is read from the identifiers.org, OBO PURL
  (`http` and `https`), NCBI browser and NCBI Datasets forms, and the ITIS TSN from the one
  ITIS form the v1.0.0 contracts accept
  (`https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value=<TSN>`).
  Two TSNs are compared as two taxids are (a mismatch is a warning of the same kind); an ITIS
  TSN next to an NCBI taxid is reported as not directly comparable, even when the numbers
  coincide, and no ITIS-NCBI mapping is inferred (T026b; Tools#362). All are warnings.
- **FR-012**: Diagnostic codes are append-only: new `R11.raw-record-marker` (error),
  `V8.earlier-major` (warning) and the `MIGRATE.*` family; `diagnostics.snapshot.json` updated.
- **FR-013**: Any native whitespace or non-blank test uses one shared predicate equal to the
  schema class `[\t-\r \x1c-\x1f\x85\xa0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000\ufeff]`,
  tested against the pattern over all of U+0000–U+FFFF.

### Engine: migrate

- **FR-014**: `Engine::migrate` takes a FASTA/GFA/GFF3 file (whole or streamed) or YAML/JSON
  metadata, an optional list of RFC 6902 operations (`add`, `replace`, `remove`, `test`), an
  optional migration ledger and flags. It returns a status (`migrated`, `unchanged`,
  `needs-input`, `refused`), the output bytes when migrated, the changes made, the remaining
  problems with JSON Pointers and suggested operations, the checksums before and after, and
  diagnostics.
- **FR-015**: Automatic changes: `schema` → the type's v1.0.0 w3id URL; `schemaVersion` →
  `'3.0'`/`'2.0'`; FASTA header values with `>`/`@` written as `\x3E`/`\x40`; the root checksum
  recomputed; the identifiers.org taxonomy leading-zero fix (research R-09; there is no
  `http` → `https` rule); `derivedFrom[].checksum` values found in the supplied ledger replaced
  by their new values; nothing else.
- **FR-016**: Migrate requires the input to read, select and (for files) verify under its own
  contract; otherwise `refused`. It never stamps a new checksum over a mismatching file.
- **FR-017**: The payload is byte-identical (`strip(migrate(x)) == strip(x)`), the output is
  valid under v1.0.0 when the status is `migrated`, and migrate is idempotent.
- **FR-018**: A migration of a file with a checksum can add `{file, header_type, old, new}` to
  a ledger, which is rewritten atomically after the output is in place; a derived file's `derivedFrom[].checksum` that no ledger entry covers is reported as a warning
  ("parent may have been migrated"), never changed.

### Bindings and hosts

- **FR-019**: C ABI 0.8: `fh_engine_migrate_bytes`, `fh_engine_migrate_file` and their result
  accessors; behaviour changes (V8, R11, default profile) documented; exact-minor match while
  0.x.
- **FR-020**: PyO3: `Engine.migrate(...)`, `Engine.migrate_path(...)`.
- **FR-021**: Wasm interface 0.12 (after #345's 0.11): `fh_migrate_bytes` and
  `fh_migrate_stream_*`, with the JS and Java hosts in `crates/fair-bioheaders-tools-wasm/`.
- **FR-022**: Tools-Python, Tools-JavaScript and Tools-Java send v1.0.0/V8 records to the
  engine, add `migrate` to their CLIs as a thin wrapper, and never compile v1.0.0 bytes into a
  host-native validator.
- **FR-023**: gff3-validator's `headers` extra admits the toolkit release that supports v1.0.0.
- **FR-024**: The Specification's toolkit pin moves to that release and its `v1.0.0` known gaps
  are removed in the same Specification PR.

### Release

- **FR-025**: A written stability promise for toolkit 1.0 (research R-12) is reviewed by both
  maintainers before engine 1.0.0 is tagged.

## Success criteria

- **SC-001**: Engine conformance: every vector of the pinned #331 corpus (then of the v1.0.0 tag)
  agrees with the manifest; zero known gaps; the released corpora are unchanged.
- **SC-002**: The Specification's `check_conformance.py --converter` job passes against the
  pinned toolkit release with every `v1.0.0` known-gap entry removed.
- **SC-003**: Migrate over every valid 2.x/1.x FASTA, GFA and GFF3 vector of the v0.6.0 and
  `34bbe21a` corpora ends either `migrated` (valid under v1.0.0, payload identical, idempotent)
  or `needs-input` with at least one named pointer; never with an invalid output.
- **SC-004**: Native, PyO3, C ABI and Wasm (Node, Chicory) give identical migrate output bytes
  and equal result documents on the parity corpus, modulo key style (the C ABI document is
  `camelCase`; contracts/migrate.md M9, M14.4). The ledger document is byte-identical.
- **SC-005**: No validation throughput regression above 5% on the SC-006 benchmark (specs/018).
