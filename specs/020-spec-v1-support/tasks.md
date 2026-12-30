# Tasks: Engine and host support for specification v1.0.0

`[P]` marks tasks that can run in parallel with the other `[P]` tasks of the same phase.
The Specification is pinned at the revised #331 head `6c89838`. Each PR row in [plan.md](plan.md#pr-breakdown-tools) ends with: open the PR with the
`p14-receipt v1` block, independent Fable review, fix every finding, current-head CI green, hand
the merge command to a maintainer.

## Phase 0: Planning (P0)

- [x] T001 Read #330, #331 (`69c31ea`), SCHEMA-CHANGES-v1.0, SCHEMA-VERSIONS V8, FORMAT R11/R14,
  the new vectors and `toolkit-pin.json`; inventory engine selection, checks and bindings.
- [x] T002 Check open PRs and branches in Tools, Tools-Python, Tools-JavaScript, Tools-Java and
  gff3-validator for overlap (research R-14).
- [x] T003 spec.md, research.md, plan.md, tasks.md; draft PR referencing Specification#330.
- [x] T004 Maintainers answer the open questions in plan.md (Adam, 2026-12-21; plan.md
  Decisions). Decision 1 is pending David's confirmation on Specification#331.
- [x] T005 Re-read #331 at its revised head `6c89838` (470 vectors); pin that commit; update
  spec, research and plan (R11 raw-line rule, taxon forms, ASCII links, non-blank list items,
  `unsupportedReleases`).

## Phase 1: Contracts in the bundle (P1)

- [x] T010 `refresh_bundle.py --spec <checkout> --release vX.Y.Z`: from the release tag (present
  in the canonical repository, `preRelease` cleared there) or else from the checked-out commit
  that prepares it; every byte via `git show <commit>:<path>`; write `fhr-3.0.json`,
  `fhp-2.0.json`, `fhgff3-2.0.json`, the `v1.0.0` row, the `prepared` table (release → commit) and
  the `contracts` table; `specCommit` (the current release's) untouched; verify every bundled
  released file against its tag; relabel reused prepared bytes on the tag refresh; write nothing
  unless every check passes (`refresh_bundle_test.py`).
- [x] T011 `bundles/src/lib.rs`: include the new files; `Bundle` parses `prepared` and
  `contracts`; engines compile only their profile's files (`selection::profile_files`, review M5).
- [x] T011a P2 `current_fhr_version` reads `Bundle.contracts` instead of parsing the
  `schemaVersion` enum (no non-test reader of `contracts` until V8 uses it).
- [x] T012 `rust.yml` and `tests/corpus/mod.rs`: corpus `FH_SPEC_V100` at the #331 commit
  (manifest digest and vector count pinned); conformance test with an expected-gap list (vector →
  owning PR) that fails when a listed vector passes.
- [x] T013 `engine_release.py preflight`: refuse a release whose bundle has a prepared row or a
  file labelled `prepared`, or whose bundle is missing or unreadable; tests.
- [x] T014 Tests: released digests unchanged; v1.0.0 selectable by its w3id and raw tag URLs
  (V2/V3) while raw-main still selects v0.8.0.

- [x] T015 P1 opened as Tools#358 (draft): bundle at #331 `6c89838`, test-only profile
  `test-v1-prepared` (v1.0.0 by versioned URLs; replaced by `family-1` in P2), `bundle_integrity.rs`,
  C-V100 393/401 run vectors pass with 8 listed gaps (1 for P2, 7 for P7), each pinned to its
  observed wrong outcome. Review fixes (Fable, 2026-12-21): tag-refresh relabelling, upstream tag
  and `preRelease` checks, bytes from commits, the Specification branch `prep/v1.0.0-6c89838`
  keeping the pinned commit reachable (re-pin procedure in `release/ENGINE-RELEASE.md`), profile
  scoped schema compilation.

## Phase 2: Selection and schema rule families (P2–P6)

- [x] T020 [P] P2 `selection.rs`: V8 after V6, before V1/V5 (research R-05); `warnings()` adds
  V8; `Choice::Selected.rule = "V8"`.
- [x] T021 [P] P2 `data/profiles/family-1.json` (current v1.0.0) as the default profile;
  `python.json`, `test-narrow.json` unchanged; `diagnostics.rs` `V8.earlier-major`; snapshot.
- [x] T021a [P] P2 Notes from P1: the #331 V8 vectors list no `warnings`, so P2 tests the
  `V8.earlier-major` warning itself; `fasta-schema-raw-main-version-3-0-raw-record-markers` passes
  today only because v0.8.0 rejects `'3.0'` and becomes a P7 gap once raw-main selects v1.0.0;
  remove `test-v1-prepared` when `family-1` lands. `fasta-fhr3-schema-other-value` and
  `fasta-fhr3-schema-trailing-newline` pass today against v0.8.0 (V5 rejects `'3.0'`); P2 must
  confirm that the FHR 3.0 schema pattern rejects them once V5 selects v1.0.0.
- [x] T022 [P] P2 Tests: the V8 vectors (`fasta-schema-raw-main-version-2-1`,
  `-2-1-invalid`, `-2-5`, `-3-0`, FHP/FHGFF3 raw-main 1.2 and 1.5, `fasta-schema-other-value-*`);
  `test-narrow` never takes V8; V6 precedence; prepared rows skipped.
- [x] T022a P2 opened as Tools#360 (draft). `family-1` is the Rust, C ABI and Wasm default; the
  PyO3 binding keeps `python` because Tools-Python's `_engine.py` builds engines without a
  profile and reads v0.8.0 (open point). C-V100 under `family-1`: 394/401 run vectors pass,
  7 R11 gaps (P7, including `fasta-schema-raw-main-version-3-0-raw-record-markers`); C-FROZEN
  and C-SOURCE pass unchanged under `family-1`; parity tests against the toolkit 0.13 reference
  run `python` explicitly. Default engine start-up 5.2 ms / 3.11 MB live heap (`python` 3.9 ms
  / 2.38 MB).
- [x] T022b P11 (or with Tools-Python's v1.0.0 schemas, decision 7): move the PyO3 `Engine()`
  default to `family-1` once Tools-Python passes a profile or reads v1.0.0.
  Done in P11: the condition is met (Tools-Python `main` names the `python` profile,
  `_engine.PROFILE`; its CHANGELOG "Unreleased"), and T022c is done. `Engine()` and
  `NativeEngine` default to `family-1` (a behaviour change in `crates/CHANGELOG.md`); this
  repository's toolkit copy (`bioheaders/_engine.py`) now passes `PROFILE = "python"` as
  Tools-Python does; the binding's tests that compare with the toolkit 0.13 reference
  (conformance, header report, writers, strip, parent links, W6) pass `"python"`
  explicitly, and `test_versions_and_provenance` pins the new default. (P11 review: the
  `bioheaders/_engine.py` change was reverted with T022c's toolkit edits, as `bioheaders/` is
  Tools-Python's; CI's toolkit job runs Tools-Python, which names `PROFILE`, so the flip is
  safe meanwhile.)
- [x] T022c P11 precondition for T022b (P4 review, Tools#362): before PyO3 flips to `family-1`,
  Python `cross_check` / `_TAXON_ID` (`bioheaders/__init__.py`) reads the OBO PURL
  (`http(s)://purl.obolibrary.org/obo/NCBITaxon_<id>`, anchored) and compares exact ITIS TSNs
  as T026b does (mismatch, mixed-authority and "not compared" wording), both only under an
  FHGFF3 2.0 contract, as the engine does; and the
  header-report parity corpus (`gff3-header-report-parity.json`) gains OBO and ITIS
  `##species` entries.
  Done (P11 and FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python#58, merged as `5b2ad42`): the
  toolkit change lives in Tools-Python (P11 review: `bioheaders/` and `tests/` are Python-owned paths,
  `check_python_owned_paths.py`, so the first P11 edits here were reverted).
  `cross_check(metadata, directives, *, v1_forms=None)` reads both forms under an FHGFF3 2.0
  contract (`v1_taxon_forms(metadata)`: the record selects an FHGFF3 contract whose
  `schemaVersion` is major 2 or later; Tools-Python bundles no v1.0.0, so today that is never
  true outside tests), with the engine's wording and its `str::trim` and ASCII-digit rules;
  earlier contracts keep `_TAXON_ID` unchanged; its `tests/fhgff3_test.py` ports the engine's
  `species_cross_check_v100_forms` and `species_cross_check_itis` cases. Here, the manifest
  gains nine OBO/ITIS `##species` and `taxon.uri` entries (2437; Rust, PyO3 and Wasm pins
  updated, the Wasm parity total 43,692), built by the generator's own steps; their reference results were produced from
  this checkout's `bioheaders` and reproduce exactly with the pinned Tools-Python `3380f95`
  `header_report` (they pin the FHGFF3 1.x branch).
- [x] T023 [P] P3 `text.rs`: `is_schema_space(char)` equal to the schema class; exhaustive test
  over U+0000–U+FFFF against the compiled pattern; documented difference from `char::is_whitespace`.
- [x] T024 [P] P3 Tests: blank `genome`/`proteome`/`annotation`/`version`, blank author and
  software/source names, empty author arrays, nameless authors, blank list items and the
  legacy `assemblySoftware` string: one diagnostic each, pointer, message form.
- [x] T024a P3 opened as Tools#361 (draft). No engine check needed: the v1.0.0 schemas enforce
  every rule under `family-1`; `text::is_schema_space` tested on all code points (differs from
  `char::is_whitespace` exactly on U+001C-1F, U+FEFF); no native blank shortcut exists to
  replace. `v100_non_blank_by_vector` pins each C-V100 non-blank, `minItems` and author-name
  vector (code, pointer, message; one error each except `''`, which reports `minLength` and the
  class, as `jsonschema` does); combine/convert refuse blank values under 3.0 and keep them under
  FHR 2.1. Review round 1: a failed `anyOf`/`oneOf` now follows Python `best_match` (branch
  error at its pointer, e.g. `/assemblySoftware/0/name`; ties keep the `anyOf` in Python's
  words) for every contract and profile; messages use the record value's Python repr.
- [ ] T024b Follow-up (predates P3): FHR schema errors carry rule `None` (code `SCHEMA.fhr`) while
  the C-V100 manifest lists those vectors under rule V3; FHP and FHGFF3 errors carry `P1`/`G2`.
  Decide whether FHR schema diagnostics should cite V3.
- [x] T025 [P] P4 Tests: every accepted taxon form (`https` OBO, NCBI Datasets),
  rejected forms, leading zero, missing `uri`; ORCID/ROR with and without `nameType`;
  `schema.rs` error selection picks the `then` pattern error.
- [x] T026 [P] P4 `family.rs::taxon_id`: OBO (`http`/`https`), NCBI browser, NCBI
  Datasets; ITIS skip without warning for FHGFF3 2.0; vectors `fhgff3-fhgff3v2-*` expect no
  spurious warning.
- [x] T026b P4 follow-up (Tools#362, David): under the FHGFF3 2.0 contract only,
  `family.rs::itis_tsn` reads the TSN from the one ITIS form the v1.0.0 schemas accept;
  `directive_warnings` compares two ITIS TSNs (mismatch warning parallel to NCBI's), reports
  ITIS next to any NCBI form as not directly comparable (also when the numbers coincide; no
  mapping inferred) and words "not compared" as `no NCBI Taxonomy ID or ITIS TSN found`; a
  value with the ITIS prefix that is not exactly the ITIS form (`...search_value=1&id=9606`) is
  not read as an NCBI taxid.
  Earlier contracts unchanged (Python `cross_check` parity). Tests: `species_cross_check_itis`
  (unit) and `itis_species_comparison_in_verify_and_header_report` (verify and header report);
  vector `fhgff3-fhgff3v2-taxon-itis` now expects the mixed-authority warning.
- [x] T027 [P] P5 `family.rs::link_scheme_warnings`: skip fields whose schema carries a pattern
  beside `format: uri`; tests for 2.x (warning kept) and 3.0 (schema error only),
  non-ASCII and `/?#:@` authority cases. The skip applies only under a contract that states R14
  by pattern (every `format: uri` schema in it carries a `pattern`), read from the selected
  contract's bytes: exactly FHR 3.0, FHP 2.0, FHGFF3 2.0. FHR 2.x, FHP/FHGFF3 1.x, FHR 1 and FHT
  1.0 also pattern `taxon.uri` and the ORCID `uri`, and keep their warnings unchanged.
  `tests/v100_links.rs` pins it by selection (v1.0.0 stating `'2.1'` skips; V8 raw-main `'2.1'`
  and `python` raw-main `'3.0'` warn) and over the 21 rejecting C-V100 R14 vectors.
- [x] T028 [P] P5 Portability test: every `pattern` in the v1.0.0 bytes compiles in `regress`
  (`u`) and, rewritten (`\uXXXX` → `\x{XXXX}`), in `regex` as a dev-dependency; no lookaround.
  `tests/pattern_portability.rs`: every pattern in the contracts v1.0.0 introduces (FHR 3.0,
  FHP 2.0, FHGFF3 2.0; `patternProperties` keys included) compiles in both, and the two agree
  on a probe set (a match and a non-match per pattern; no `\d`/`\w`/`\b`/`\s`). Not covered:
  hosts whose `$` matches before a final `\n` (Python, PCRE, Java); the `$`-anchored fields
  without a `maxLength`/`enum`/`propertyNames` guard are pinned as a known gap. FHT 1.0,
  carried over from v0.7.0, keeps four `(?![\s\S])` lookahead patterns (not RE2-portable) and
  is out of scope. `regex` 1.13.2 was already in the lockfile through `jsonschema`: no new
  crate.
- [x] T028a Re-pin: the prepared v1.0.0 bundle moved from #331 `6c89838` (470 vectors) to
  `896341a` (478 vectors; branch `prep/v1.0.0-896341a`), which adds the trailing-line-feed
  guard `"not": {"pattern": "\n"}` beside every `$`-anchored string pattern and 8 vectors.
  `refresh_bundle.py --spec`, `rust.yml`, `C_V100`; the T028 known-gap list is now empty
  (16/26/29 `$`-anchored patterns in FHR 3.0/FHP 2.0/FHGFF3 2.0, 12/18/20 with the guard).
  C-V100: 401 of 409 in-scope vectors pass, 8 R11 gaps (P7; cleared by T043, 409 of 409).
- [ ] T028b Follow-up: unwrap `K::PropertyNames` in `schema.rs::describe` (as `python_error`
  does) so an extension key in the validate report gets `R15.unknown-field` or
  `R15.extension-not-in-version` and not the extra `SCHEMA.*` diagnostic
  (`{"pattern":"\n"} is not allowed for …`); test both codes (e.g. C-V100
  `fasta-extension-key-trailing-line-feed`, and an `x-` key under a contract without
  extensions). Its `^x-` and `\n` arms are unreachable until then. Check released-contract
  codes before and after.
- [ ] T028c Follow-up: re-measure the Wasm schema room (`combine::room::PER_SCHEMA_TEXT_BYTE`,
  4 per text byte, measured at about 1.1 before v1.0.0) for v1.0.0 records: a failing author
  `uri` with a trailing line feed quotes its value in five messages (format, guard, `agentUri`,
  guard, `then` pattern).
- [x] T029 [P] P6 `schema.rs`: one `R4.non-canonical-checksum` for root and `derivedFrom`
  checksums under the canonical pattern; R15 minor gate only for multi-minor contracts; FHR
  `schema` pattern tests (V5 value with `'3.0'` invalid). `Schemas::states_r4_by_pattern`
  (from the selected contract's bytes: every declared `checksum` carries
  `^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$`; exactly FHR 3.0, FHP 2.0, FHGFF3 2.0; FHT 1.0
  patterns only its parents) and `Schemas::check_record` (the engine's one entry point for schema plus R4; `validate` stays unfiltered): under it each non-canonical checksum is
  one R4 and the schema's `pattern`/`minLength`/`maxLength` errors on that value are dropped;
  elsewhere the first R4 only, beside the schema errors (unchanged). R4 survives (specific
  code, the one 2.x gives, the one Python appends; R-04). The R15 `^x-` gate arms (`describe`,
  `python_error`; the `describe` one is dead until T028b) require `spans_minors` (root `schemaVersion` enum longer than one); every
  bundled contract carrying the gate spans minors, so no output changes. Before/after dump of
  C-FROZEN, C-SOURCE and C-V100 under `family-1`, `python`, `test-narrow`: only the three
  v1.0.0 R4 vectors under `family-1` differ. `tests/v100_checksum_schema.rs`. Not changed: the
  GFF3 header report keeps the Python form (schema errors, then the R4 line).
- [ ] T029a Follow-up (P6 review): de-duplicate the GFF3 header report's `schema` check
  under the v1.0.0 contracts (today: the schema `pattern` error, then the `R4: …` line) once
  Tools-Python gains v1.0.0 and its form for 3.0 is known. The R4 line comes last, so
  `take(5)` can drop it from the check text when there are five or more schema errors.
- [ ] T029b Follow-up (P6 review): in the verify-report path a `minLength` error reads
  `… should be non-empty` whatever the limit (e.g. 44 for a short FHR 2.x checksum); the
  toolkit-parity path already says `is too short` for a limit above 1. Fixing it changes
  older-contract message bytes, so it needs its own changelog note.
- [ ] T029c Follow-up (P6 review): quote the value, or say why it is not canonical (length,
  character, unused bits), in the `R4.non-canonical-checksum` message; under the v1.0.0
  contracts it now replaces the schema error that quoted the value.
- [x] T030 Each of P2–P6 removes its entries from the expected-gap list (P2: done in Tools#360;
  P5: none listed, the C-V100 R14 vectors already passed on verdict; P6: none listed, the
  C-V100 R4 and `schema` vectors already passed on verdict). The remaining 8 gaps were P7's;
  P7 removed them (T043), so the list is empty.

## Phase 3: R11 keyed (P7)

- [x] T040 `diagnostics.rs`: `R11.raw-record-marker` (Error, Family); snapshot.
- [x] T041 `engine.rs`/`family.rs`: R11 after selection, FH header lines only, header type from
  selection, numeric `(major, minor)` comparison; warning for unreadable versions and unloaded
  records (research R-06).
- [x] T042 Tests: `fasta-fhr3-raw-record-markers`, `fhp-fasta-fhp2-raw-record-markers` (error),
  the escaped vectors (valid), GFA/GFF3 raw-marker vectors (valid), `"10.0"`, `"3.10"`, `"3"`,
  number `3`, v1.0.0 URL with `"2.1"` (warning), ordinary `;` comment line with `>` (no R11).
- [x] T043 P7 done: `Selector::raw_marker_is_error` (FHR ≥ `"3.0"`, FHP ≥ `"2.0"`, the stated
  version read as `"M.N"` without leading zeros, as FORMAT.md R11 and `major_minor` read it) and
  `family::record_markers`. As FORMAT.md R11 says, `"10.0"` and `"3.10"` are errors (numeric
  comparison: 10 > 3, 3.10 ≥ 3.0); `"3"`, the number `3`/`3.0`, `"03.0"`, a missing version, a
  v1.0.0 URL with `"2.1"`, a record that does not load and a V4/out-of-profile selection keep
  the warning. The rule is keyed to the stated version, not the selected contract, so under
  `family-1` a record citing an earlier release but stating `"3.0"` (already invalid by its
  `schemaVersion` enum) gets the error as well. A profile whose current contract of the type
  predates the rule (`python`, `test-narrow`) always warns. Review round 1: versions compare as
  digit strings (length, then text), so `"99999999999999999999.0"` is an error too; the error
  names the selected type (`FHP header line N`) and its advice follows where the character
  sits (`family::marker_places`, a line scan: a YAML comment, a folded block indicator, a block
  scalar's content, otherwise a value), in FORMAT.md R11's words; it ends with `(an error from
  FHR 3.0 and FHP 2.0; FAIR-bioHeaders-Specification docs/FORMAT.md R11)`. The warning text is
  unchanged. Before/after dump of
  C-FROZEN, C-SOURCE and C-V100 (verify and validate) under `family-1`, `python` and
  `test-narrow`: only the 8 R11 vectors under `family-1` differ, and only by code, severity,
  that note and the Family layer status. `V100_GAPS` is empty: C-V100 409 of 409 in-scope
  vectors pass. `tests/v100_raw_markers.rs`.

## Phase 4: Migrate (P8, P9)

- [x] T050 P8 `migrate.rs` (contracts/migrate.md M13.1): `MigrateOptions` (operations, edits,
  ledger, `check_only`, label; no in-place option), `Migration` (status, output, changes, needs,
  warnings, checksums, diagnostics, ledger entry), `MigrateError`, `Ledger`, `MigratePaths`,
  `check_paths`, `AtomicOutput`; precondition via the normal validate path; `unchanged` for
  already-current records and FHT, but a ledger match relinks them (`migrated`, M3.3);
  `refused` for FHR 1, V7 drafts and FHGFF3 FHGM carriers.
  P8 done as `src/migrate/` (`mod.rs`, `pointer.rs`, `limits.rs`, `ledger.rs`, `needs.rs`,
  `paths.rs`, `tests.rs`). **P9 boundary:** the record transform is `pub(crate)`
  `migrate::prepare` (M3.1 step 1, before the input is opened) and `migrate::migrate_record`
  (steps 2 to 8 over the source's engine `Report`: `Verify` for a file, `Validate` for
  metadata). It returns `Migration` with the working record in the crate-private `record`
  field; P9 writes it (A5, A7, M5.1), restamps (A6, `checksum_after`), returns the ledger
  entry of a migrated file after the `ledger-conflict` check (step 9, `Ledger::insert` on a
  copy), checks the written output (M10.1) and the written header's limits, and sets
  `output`, `output_bytes` and `compression`. Until then the module carries
  `#![cfg_attr(not(test), allow(dead_code))]`. `check_paths` and `AtomicOutput` are done
  (M13.1, Unix identity by device and inode). Also for P9: the needs check reserves its
  room through `combine::room` (`schema_fits`) and `migrate_record` returns `OutOfMemory` when
  a check was skipped, so P9 arms a `SchemaRoom` around the call as the engine's reads do; the
  working record's copy, the operation values copied into it and the `changes[]` vectors grow
  infallibly (`clone`, `Vec::with_capacity`), so under the Wasm room P9 reserves room for the
  working record (`check_room`) before `migrate_record`, or makes those copies fallible (M12).
  **Settled in P9:** the file layer arms a `SchemaRoom` around every `migrate_record` call and
  reserves twice the working record's `check_room` first (`file.rs` `reserve_record_room`);
  the header lines it holds, the output buffer and the restamp grow fallibly (`try_reserve`),
  and an allocation failure is `OutOfMemory`. SIGINT belongs to the CLI, which is Tools-Python
  H1 (T070), not this crate: it lets `AtomicOutput` drop; a process killed outright leaves its
  `.NAME.fhmigrate-XXXXXX` file (documented on `AtomicOutput`). `container`, `compression` and
  `operations_applied` were made public `Migration` fields in P9; David's decision on T054a
  item 9 (2026-12-23) made them crate-private again (with the `Compression` type), as are
  `source_schema` and `source_schema_version`: the M9 document writes them all.
- [x] T051 P8 RFC 6902 subset (`add`, `replace`, `remove`, `test`) over `Value`, JSON Pointer
  errors as usage errors; tests from RFC 6902 appendix A where applicable.
  Done: A.1 to A.5, A.8 to A.10, A.12 to A.16 as written; A.6/A.7 (`move`, `copy`) are
  `unsupported-operation`; A.11 (an unknown member) is `bad-operation`, not ignored (M6.1).
  The CLI edits (M6.3) and their validation are in the same module.
- [x] T052 P8 Automatic changes and normalizations (research R-09); ledger replacement of
  `derivedFrom[].checksum` and `MIGRATE.parent-unmapped` warning (R-10).
  Done: A1, A2, A3, A4, A4' and A6' (M5), the root member placement before `checksum`, the
  ledger merge and conflict messages with source and line (M8.1), M8.2, the M4.1 exception
  with a lenient decoder of the unused bits, and the already-current relink and identity
  entry (M3.3). A5, A6, A7 and the M5.1 items are P9.
- [x] T053 P8 `needs` report: run v1.0.0 validation on the transformed record and turn each
  remaining error into a pointer plus suggested operation; never change those fields.
  Done: every M7.1 reason, keyed on the error's schema path with `$ref` resolved, `anyOf`
  descended by instance type, deduped by (pointer, reason) with `R4.*` first, ordered as M7
  (highest index first), defaults assigned as M7 says, and `cli` alternatives; M5.2 numbers.
- [x] T054 P8 `diagnostics.rs`: the ten `MIGRATE.*` codes of contracts/migrate.md M11.1
  (`source-invalid`, `checksum-mismatch`, `unsupported-source`, `fhgm-carrier`, `needs-input`,
  `input-changed`, `parent-unmapped`, `parent-checksum-recoded`, `comment-removed`,
  `checksum-not-recomputed`) and the M11.2 vocabularies in the snapshot; `MIGRATE` prefix
  allowed in the registry test.
  Done: the vocabularies are snapshotted under `migrateStatus`, `migrateUsageCodes`,
  `migrateNeedReasons`, `migrateChangeKinds`, `migrateOperationNames` and `migrateErrorKinds`,
  and the registry test checks them append-only.
- [ ] T054a Follow-ups from P8 for David (contract gaps; decide or amend migrate.md). P8
  implements the conservative default named in each item:
  (1) M4.1 says a non-canonical root checksum line fails R3; the engine's checksum layer
  reports `R5.checksum-line-content` (a checksum line must hold a canonical value), so the
  refusal lists R4 and R5. The summary is `MIGRATE.checksum-mismatch` as specified.
  (2) M5.2 names no registry code for a `number-not-representable` need; P8 uses
  `MIGRATE.needs-input`. (3) An absent FHR `schema` (V5) is `schema-error` (the table keys
  `schema-not-fair-bioheaders` on the pattern only). (4) A `link-form` or `value-form` `remove`
  alternative is offered only for an optional field or a list item: removing a required
  field cannot resolve the need. (5) A caller-written `derivedFrom[].checksum` that does not
  have the M4.1 shape is `value-form`, not `parent-checksum-non-canonical` (no canonical
  value exists). (6) `no-target` is not decided for FHT (it has no target; it is already
  current). The `target` of an already-current record is its own contract, and its
  `target.schema` is the record's own `schema` value (null when not a string), not a
  synthesised w3id URL. (7) Ledgers: `ledger_version` must match `^1\.[0-9]+$`; a later minor
  (`1.7`) or keys the engine does not know are read, but such a ledger is not rewritten
  (`Ledger::rewrite_json` is `bad-ledger`: rewriting would drop data); an empty document reads
  as an empty ledger. Read limits: at most `metadata_bytes`, one node per 22 bytes plus 16, depth 8,
  scalars up to `metadata_bytes` (a ledger is exempt from `scalar_bytes`, M12); 10,000 entries
  read. The exact limits are David's to set. (8) `check_paths` folds case by NFC, then
  `to_uppercase().to_lowercase()` (`std` has no full Unicode case folding; this covers `ß`/`SS`
  and the final sigma), and compared canonical paths on non-Unix hosts; since spec 021 (D1, T064 to T066) Windows
  compares the volume serial number and file index. On Windows `AtomicOutput` does not clear a read-only target's attribute:
  the rename over it fails as an I/O error and the target is kept (replacing a file its owner
  marked read-only is refused, not forced). (9) The `Migration` struct of M13.1 lacks `container`, `compression` and
  `operations_applied`, which M9 writes; P8 keeps them crate-private for P9 to settle.
  (10) The M9.2 error document's `source` stays null: `MigrateError::Usage` carries no
  selection (its variant is `#[non_exhaustive]`, so P9 can add one). (11) C-V100 has no migrate
  vectors; the M14.3 sweep and the corpus-built ledger chain are T056. (12) Operation and edit
  values count toward `yaml_nodes`, `yaml_depth` and `scalar_bytes` as they apply (M12); the
  first one over the limit refuses with the `LIMIT.*` diagnostic alone (exit 4), even when a
  later operation would have been a step-5 usage error (`pointer-not-found`): M3.1 orders step
  5 before step 7, but the composed record cannot be held to find out (the never-trap rule).
  Values built in Rust are held to the same limits, measured without recursion. The check is
  of the running record, so a transient high counts: `set`s run before removals (M6.3), and
  `--remove /big --set /x=<big>` can pass a limit the final record would fit. M3.1 should say
  that a limit reached while the operations and edits apply wins over later steps. (13) Options
  and patch documents: at most `metadata_bytes`; nodes at most five times `yaml_nodes`; depth
  `yaml_depth` plus 3; scalars up to `metadata_bytes` (a ledger's text is one string). Over
  any of these: `bad-options` (M3.1 step 1, also for `parse_patch`); a malformed patch stays
  `bad-operation`. A single value over `scalar_bytes` reads and is `LIMIT.scalar-bytes` when it
  applies. (14) A file input is refused `checksum-mismatch` unless its checksum layer passed and
  matched; a report from another pipeline than `Verify` (the layer did not run) is refused too.
  A file whose record did not read stays `source-invalid`. (15) A migratable source whose only
  schema errors are M4.1 parent checksums but whose file checksum fails is refused
  `checksum-mismatch` with every R4 listed: a checksum failure is "another error". (16) On an
  already-current record, `remove` then `add` of the same value is judged by the result (M3.3's
  structural comparison): restored at the same array index it is `unchanged`; re-added as an
  object member it moves last (before `checksum` at the root), so the order differs and it is
  `already-current`. M3.3 says a `remove` is never a no-op; decide whether the pair is.
  (17) A blank value that also fails a `not` or `format` keyword is one need (`blank-value` or
  `blank-item`), not also `value-form`. (18) A suggestion whose pointer holds `=` is given in
  `cli` as a `--patch` document (M6.4: `--set` splits at the first `=`); M7 should state that
  such a `cli` entry is prose (a note naming the document), not options to run as written.
  (19) The migrate module is `#[doc(hidden)]` until P9 adds its `Engine` entry points.
  (20) An append `/a/-` and a `set` of an index `/a/N` of the same array are `bad-options`,
  decided against R0 (only there is `/a` known to be an array); an append with a removal of
  an index is allowed (M6.3), and an object's members `-` and `0` are two members. M6.3's
  validation list should name the append-and-index-set case.
  **David's decisions on items 1 to 20 (2026-12-23)**, recorded on his instruction
  (`notes/david-t054a-1-20-decisions-2026-12-23.md`; contract M16.1). He accepts the P8
  defaults with the refinements below; they are contract decisions, kept apart from review
  findings. Status after the 2026-12-23 reconciliation (branch `v1-t054a-decisions`):
  - [x] (1) R5 for a malformed physical checksum line, R4 for a non-canonical encoding, R3
    only for an actual mismatch. Code matched; M4/M4.1 amended; the test asserts no R3.
  - [x] (2) `MIGRATE.needs-input` for a number that cannot be represented exactly; never
    silently rounded. Code matched; M5.2 amended; test strengthened.
  - [x] (3) An absent FHR `schema` is `schema-error`. Code matched; M7.1; test added.
  - [x] (4) Removal only for optional fields or list items. Code matched; M7.1 (`link-form`
    row fixed); test added.
  - [x] (5) `value-form` for a parent checksum outside M4.1's shape; the exception only for
    eligible migratable records. Code matched; M4.1, M7.1; test added.
  - [x] (6) A valid current (FHT 1.0 included) record is `unchanged`; its own `schema` is its
    target's; `no-target` only when the profile lacks a target. Code matched; M3.3; test added.
  - [x] (7) Ledger `1.x` syntax; later minors and unknown keys read, kept, never rewritten;
    bounded read limits specified (M8, M12) and tested at and over each.
  - [x] (8) NFC and conservative collision checks; exact folding documented (M13.1);
    platform tests (a folding-file-system probe test; `cfg(windows)` read-only target test,
    not run on this Linux host). The gap kept then, the Windows file identity by
    canonical path, is closed by spec 021 (D1, T064 to T066): volume serial and file index.
  - [x] (9) `container`, `compression`, `operations_applied` crate-private again (with
    `Compression`); the M9 document is unchanged. **Public API change.**
  - [x] (10) Null error `source` when unavailable; known source identity kept. Code matched
    (P9 `ErrorContext`); M9.2 amended.
  - [ ] (11) Dedicated C-V100 migration vectors before claiming migration conformance:
    spec-repository work, open. No document here claims migration conformance (contract
    status line and M14.3 say so).
  - [x] (12) The first limit passed while operations apply refuses, transient peaks included,
    before a later step-5 usage error. Code matched; M3.1 step 5; tests added.
  - [x] (13) Options and patch limits accepted provisionally; overflow-safe; boundary tests;
    oversize is `bad-options`. **Code changed**: the node limit is exactly 5 × `yaml_nodes`
    (P8 had added 16). M12 table.
  - [x] (14) File migration refused unless checksum verification succeeded, including when it
    did not run. Code matched (tests `a_file_input_needs_a_verified_checksum...`,
    `an_unverified_checksum_says_so`); M4 amended.
  - [x] (15) A checksum failure with M4.1 parent findings refuses, every R4 listed. Code
    matched (`the_m4_1_exception_does_not_hold_with_a_checksum_failure`); M4.1 amended.
  - [x] (16) Remove-and-add on a current record judged by the result, subject to integrity
    and reserved fields. Code matched; M3.3 amended; test added for the restrictions.
  - [x] (17) No duplicate blank and value-form needs. **Code changed** (with review thread
    #380, needs.rs:360): a blank value's `link-form` is dropped too. M7.1; test added.
  - [x] (18) A `cli` entry for a pointer holding `=` is explanatory prose naming the
    `--patch` document. Code matched (`a_pointer_with_an_equals_sign_is_given_as_a_patch`);
    M7 amended.
  - [x] (19) The public surface is documented (module rustdoc "Public surface", M13.1
    "Public items"); every public item is intended, the rest crate-private or
    `#[doc(hidden)]`.
  - [x] (20) Append plus index `set` of one array is `bad-options`, decided against R0; append
    plus index removal allowed and deterministic. Code matched; M6.3 amended; regressions added.
  P9 additions (T055, T056), as the P9 review sorted them:
  (21) **Amends M3.1 (for David to apply).** Step 7 (the written header over `header_bytes` or
  the header limits) and step 8 (needs): when both apply the result is `needs-input`, since the
  header that would be written is not final until the needs are resolved. The step-7 limit is
  checked only when the result would otherwise be `migrated`. M3.1 should say so.
  (22) **Decide (M12 wording).** What `header_bytes` counts besides the header: the lines before
  or among the header lines (M5.3: comment or blank lines before or between `;`/`#~` lines, and
  the GFF3 `##gff-version` lead) are held in pass 1 to be written after the new header, so they
  count with the header (`LIMIT.header-bytes`, exit 4; raise the limit to migrate). Lines after
  the last header line are not held and do not count: a valid FHGFF3 file with any number of
  `##sequence-region` directives after its header migrates. While the header block is open
  migrate cannot know which lines are after the last header line, so once the held lines pass
  the limit it decides the provisional record from the header lines read so far and stops
  holding; a header line after that is among lines over the limit, and refused. Gzip input is
  fed to that check in pieces small enough that inflation reaches the limit, not memory.
  M12 should state the rule (and that it is per-file, not a separate limit); the alternatives
  were a separate held-lines limit or spooling, neither needed for directives after the header.
  (23) **Needs David.** The SC-003 sweep resolves `needs-input` with values keyed by need reason
  (`tests/data/migrate/sweep-values.json`), not by schema path: the schema path is not a field
  of the public `Need` (M7 lists pointer, reason, code, message, suggestions, cli). Decide
  whether `Need` should carry it, or M14.3 should key on the reason.
  (24) **Needs David.** M14.3's ledger round trip lists "an FHT 1.0 child of the parent", but
  FHT 1.0 fixes `derivedFrom[].headerType` to `FHT`, so it cannot cite an FHR parent as one.
  The test's FHT child cites the parent's checksum with `headerType: FHT`; it is relinked
  (`migrated`, M3.3) by the ledger, but verify-links is checked only for the FHP and FHGFF3
  children. Decide whether M14.3 should drop the FHT child or FHT should allow other parent
  types.
  (25) *Informational.* The Rust `Container` has no JSON-LD or microdata, so
  `unsupported-container` is never produced by this crate; the sweep counts those vectors
  separately. It stays in the vocabulary for the bindings.
  (26) **Needs David.** A `comment-removed` change's `line` is the 1-based line of the file (as
  a diagnostic's `header_line`; lines end at LF, CRLF or a lone CR, not at U+0085, U+2028 or
  U+2029), not of the header text. `marker-escaped` counts markers in member names as well as
  values. M5.1 should say both.
  (27) *Informational.* A metadata output is released only at `finish`, after the digest of the
  second read matches, so the stream's output budget does not apply to it (it is at most
  `metadata_bytes`); a file's output streams during pass 2 and is checked at `finish` (a
  mismatch makes the whole result `refused`, so a streaming host must discard what it wrote).
  P12 (Wasm, JS, Java): the stream binding must document that a metadata output arrives whole
  from `finish`, whatever budget the host set.
  (28) *Informational.* The provisional header (read once the header block ends, so pass 1 can
  hash the new coverage) is checked against the full `Verify` result at the end of pass 1; a
  difference is an internal error (`migrate bug [provisional-differs]`). The record checks
  therefore run twice on a file input. A change to the header lines alone between the passes
  is not seen by pass 2 (it writes pass 1's header and checks the payload), so the output is
  still a correct migration of the file pass 1 read. (Superseded by David's item 28 below:
  pass 2 now compares the whole input.)
  (29) **Decide (bindings' host-misuse errors; from the P10 review).** The C ABI gives
  `FH_E_STATE` (a second commit, a commit of an in-memory result, a write after an atomic
  commit, the ledger of a `check_only` result or of an uncommitted file result) as plain text,
  not an M9.2 document: host misuse says nothing about the input, and `error.kind` has no value
  for it (`internal` would misreport it). An argument the engine never sees as a value (an
  unknown container, an unreadable path) is the usage error `bad-options`, pointer null
  (`MigrateError::bad_options`); so is an engine `InvalidArgument` (an input that is a
  directory or not seekable), so the return code, the document and the CLI exit code (2) agree. PyO3 (P11, `RuntimeError`) and Wasm (P12) will copy this; M9.2
  and M6.5 should say so, or name a `state` kind instead.
  **David's decisions on items 21 to 28 (2026-12-23)**, recorded on his instruction
  (`notes/david-t054a-21-28-decisions-2026-12-23.md`; contract M16.1). Item 23 is the SC-003
  sweep-keys item above; the P10 host-misuse item (29) (`FH_E_STATE` plain text) is not
  decided and stays open.
  - [x] (21) `needs-input` when unresolved metadata prevents a final migration; the written
    header limit is checked only when the result would otherwise be `migrated`; hard limits stay
    in force. M3.1 steps 7 and 8 amended; test `needs_win_over_the_written_header_limit`
    added. **Code changed** after review: the held-lines `header_bytes` limit (M12) now refuses
    whatever comes after the precondition (needs, an unchanged or already-current record, a
    step-5 usage error); before, it was checked only for a `migrated` result. A step-2 usage
    error and an M4 refusal come first. Tests: the gzip comment-lines input with
    `remove /taxon/uri` is `refused` `LIMIT.header-bytes`, not `needs-input`;
    `step_2_and_m4_come_before_the_held_lines_limit` (6 MiB and 100 bytes over).
  - [ ] *Note for David (from the re-review): limit vs M4 refusal: M4 wins.* A tampered file
    whose held lines are also over `header_bytes` is refused as tampered
    (`MIGRATE.checksum-mismatch`, exit 1), not `LIMIT.header-bytes` (exit 4): M4 is step 3 of
    M3.1 and the more useful answer. Overrule if the limit should win.
  - [x] (22) Held lines: the current approach accepted (lead and lines before or among the
    header lines count against `header_bytes`; later lines streamed; a late header line after
    the budget forced a decision is `LIMIT.header-bytes`). Code and tests matched; M12 amended.
  - [x] (23) Sweep keys: public `Need` unchanged; the sweep keys values on reason and instance
    pointer (author `uri` by `nameType`, ordinary links; taxon URIs by their own reasons) and
    fails explicitly on a missing value or a need its value did not clear.
    `tests/migrate_corpus.rs`, `sweep-values.json`; M14.3 amended. (No decision in the golden
    changed.) After review: `the_pointer_keyed_sweep_values_clear_real_needs` shows the ORCID,
    ROR, taxon and default link values clearing real needs on a synthetic record (the corpus
    reaches only `/relatedLink/*`), and the unreachable `link-form` key `/taxon/uri` is gone.
  - [x] (24) The FHT 1.0 child of an FHR parent is removed from M14.3 and the ledger round
    trip; replaced by an FHT 1.0 parent and FHT 1.0 child (identity entry, `unchanged`,
    verify-links). FHP/FHGFF3 → FHR checks kept.
  - [x] (25) JSON-LD and microdata vectors are counted as excluded, not passes (golden
    `excluded` lists; 63, 65 and 69 vectors).
  - [x] (26) `comment-removed` gives physical file lines (LF, CRLF, lone CR; U+0085, U+2028,
    U+2029 are content); member-name markers count. Code matched; M5.1 amended; file test
    added (all three line endings).
  - [x] (27) Metadata emitted at `finish` with separate accounting, file output provisional
    until `finish`, consumers discard on failure: documented in M12 and on `MigrateStream`
    for P12.
  - [x] (28) Header-only changes between the passes are detected and refused
    (`MIGRATE.input-changed`). **Code changed**: pass 2 compares a keyed digest of the whole
    raw input as well as the stripped stream (the raw bytes as fed, so a different compression
    in pass 2 is a change too). Tests: a header-only change (stream and path forms, plain,
    gzip, BGZF, a length-changing header, a GFF3 lead line) separately from the payload change.
  - [ ] *Question for David (small; from the review of these decisions).* The options and patch
    node limit is exactly 5 × `yaml_nodes`, as decided (P8's `+ 16` removed). At a very small
    `yaml_nodes` the document's own wrapper has no headroom: a patch spends one node on its
    array and three on each `remove` (the object, `op`, `path`), so with `yaml_nodes = 1` a
    patch holds one operation and an options document that also carries `edits` or a `ledger`
    may be `bad-options` although its record values are tiny. Keep exactly 5× (the record limit
    makes such engines impractical anyway), or add a small constant for the wrapper? M12 notes
    it.

  **P11 (PyO3) questions for David** (T061, T022b, T022c; the binding copies the C ABI where
  M13.2 is silent). Each has a proposed answer from the P11 review (Fable, coordinator),
  implemented and written into migrate.md as "proposed", for David to confirm:
  (30) **Confirm.** `AtomicOutput` as a context manager: P11 deletes the temporary file on
  *any* exit without `commit()`, also a clean one, as the `migrate_path` result and the C
  ABI's free do. *Proposed:* keep explicit commits; M13.1's "Python: leaving the `with` block
  on an exception" now reads "without `commit()`".
  (31) **Confirm.** `migrate_check_paths(...)` and `AtomicOutput(target)` have no engine in the
  old M13.2, but their M9.2 error documents carry provenance (the C ABI passes an engine).
  *Proposed:* keep the keyword `engine=None`; the default's provenance is that of one cached
  `Engine()`, a `family-1` engine with the default limits (documented in the README, the
  docstrings and M13.2).
  (32) **Confirm.** `PathMigration.ledger_merge(ledger_json=None, *, source="ledger")`, like
  `fh_migrated_ledger_json`, raises `RuntimeError` for a check and for a migrated result
  before a successful commit; both ledger calls take a keyword `source` (the ledger's name in
  messages). *Proposed:* both are in M13.2, which says `Engine.ledger_merge` cannot enforce
  the commit order and `PathMigration.ledger_merge` is the safe route.
  (33) **Confirm.** *Proposed:* a wrong Python type (`operations=42`, an `object()` value,
  `check=1`, a non-`str` label) stays `TypeError`, no document. A value that has the right
  type but no form the engine can read, a string with a lone surrogate (in `operations`,
  `edits`, `ledger`, `label`, a ledger text or entry, `source`), a `str` path the file
  system encoding cannot represent (every path of `migrate_path`, `migrate_check_paths` and
  `AtomicOutput`; on POSIX a lone surrogate other than a surrogate escape) or a NaN or
  infinite `float` or `Decimal`, is now `MigrateUsageError` `bad-options` with the document,
  so `except ValueError as e: e.document` works for every value error. An `int` past
  CPython's 4300-digit string limit is passed exactly (through `Decimal`). Tested.
  (34) **Confirm.** *Proposed:* no; `ledgers` stay paths for the same-file check only, the
  C ABI shape; the host reads the ledgers and passes their text in `ledger`.
  (35) **Confirm.** *Proposed (implemented):* each JSON-text part is read on its own
  (`MigrateOptions::from_part_json`): its own length is checked against `metadata_bytes`
  first, every M12 options limit applies per part, a message names the part (`operations`,
  `edits`, `ledger`) and counts positions from the start of its text. M12 says so.
  (36) **Confirm.** *Proposed:* the signatures as implemented (`migrate_path`'s arguments
  after `patch` keyword-only; `migrate`'s positional as M13.2; `check` a `bool`), with
  `MigrateUsageError` (a `ValueError`, not an `EngineError`), `MigrateResult` (the dict with
  `report_json`), `PathMigration` and `AtomicOutput` named in M13.2, and the shared report
  dict (`PathMigration.report is commit()`) documented.
  (37) *Informational (T022c), accepted.* Tools-Python bundles no v1.0.0, so `cross_check`
  reads the new taxon forms only when a record selects an FHGFF3 2.0 contract, which today
  happens only in tests (a monkeypatched selection); the engine's FHGFF3 2.0 branch has no
  header-report reference until the toolkit reads v1.0.0. The nine new manifest entries
  exercise the FHGFF3 1.x branch; their results were produced from this checkout's toolkit
  copy and reproduce exactly with the pinned Tools-Python `3380f95`. The toolkit change
  itself is Tools-Python #58 (merged, `5b2ad42`), not this repository's `bioheaders/`.

  **P12 (Wasm 0.12, JS, Java) questions for David** (T062; the binding copies the C ABI where
  M13.2 is silent). Each has a proposed answer from the P12 review (Fable, coordinator),
  implemented, for David to confirm:
  (38) **Confirm.** The M9.2 document is a trailing `"document"` key of the Wasm failure JSON
  (`{"error","code","message"[,"reason"],"document"}`), `"reason"` the usage code.
  *Proposed:* yes; the document may be absent on `FH_E_RANGE` (and on a usage error built
  with memory nearly full), `reason` is then still there and authoritative.
  (39) **Confirm.** `hash_end`'s `done` embeds the document and `finish` returns it again;
  `write` carries `output_bytes`. *Proposed:* yes, both.
  (40) **Confirm.** `fh_migrate_ledger_merge` takes no source name: the ledger's source in
  messages is fixed as `ledger`, its JSON `{"ledger_bytes": n}`. *Proposed:* keep the fixed
  `ledger` for 0.12 (a source argument can come in a later minor).
  (41) **Confirm.** `finish` releases no data unless the status is `migrated`. *Proposed:* yes.
  (42) **Confirm.** Host path errors (`same-file`, `bad-options` from JS `checkPaths`,
  `AtomicOutput`, `migrateFile`, Java `FhMigratePaths`, `FhAtomicOutput`, `migrateFile`)
  carry `code`, `reason` and `message` and no document. *Proposed:* no document; M13.2 states
  it as a difference from the C ABI (whose path errors carry one).
  (43) **Confirm.** A ledger entry with keys beyond `file`, `header_type`, `old`, `new` is
  `bad-options` (as PyO3). *Proposed:* yes, and an entry with a duplicate key is
  `bad-options` too (the entry is read by the engine's bounded JSON reader).
  (44) **Confirm.** The M10.6 test keeps its contract name `migrate-atomic.test.mjs`, so CI
  and `npm test` also run `test/*.test.mjs`. *Proposed:* keep `.mjs` and the widened glob.
  (45) **Confirm.** The error document is omitted when the room for it cannot be reserved.
  *Proposed:* acceptable, with that room sized from the real error (its message, pointer and
  source values), so a document may be null near full memory; `reason` is authoritative.
  (46) **Confirm.** JS splices `operations`/`edits`/`ledger` into one options document and
  Java passes one options string, so M12's options limits apply to the whole document, where
  PyO3 reads each part on its own. *Proposed:* keep one options document at the Wasm
  boundary; M12 says the C ABI, Wasm, JS and Java apply the options limits to the whole
  document, PyO3 per part.
  (47) **Confirm.** `migrateFile` with a check. *Proposed (implemented):* the temporary file is
  created only once pass 1 says there is output, so an input that does not migrate (and a
  check) needs no writable directory; a check takes a null output: JS refuses `check` with an
  output up front, Java (which does not parse the options) refuses an output once pass 1
  returns `migrated` with no pass 2, and both refuse a null output for an input that
  migrates without a check, all `bad-options`, before anything is written.

  **P11 review follow-up (not P11's; not fixed here).** Deep nesting crashes the process:
  with `raise_limits={"yaml_depth": 10**7}`, a record nested 20 000 levels deep crashes
  `validate` and `migrate` (signal 11, exit 139) instead of reporting `LIMIT.yaml-depth` or a
  usage error: the recursive readers or the drop of a deep `Value` overflow the stack when the
  depth limit is raised far past its default. Predates P11. Needs an iterative reader and
  drop, or a hard depth ceiling independent of `raise_limits`, and a regression at the raised
  limit.
  Also found in the P11 fixes, engine-side: an operation value `-0.0` is written to the
  output as `-0.0` but the M9 document's `changes[].to` gives `0.0` (the document's number
  form drops the sign); every binding's report inherits it. Decide whether `changes[]` must
  keep it. Decided 2026-12-23 (Specification#330): it must; done with
  `binding::document::Signed`.

  **Review-thread fixes (graphify-labs bot, PRs #378 to #381)**, kept apart from David's
  decisions above. Each is a separate commit on `v1-t054a-decisions`; CHANGELOG "Fixed
  (automated review threads)".
  - [x] #378 `family.rs:247`: `record_marker_warnings` was public in core-v0.1.0 to v0.10.0;
    restored as a `#[deprecated]` shim over `record_markers` (eca9f0b).
  - [x] #379 `yaml.rs:100`: `Tag` stays `#[non_exhaustive]` on purpose; no change.
  - [x] #380 `needs.rs:360`: a blank link value is one need, not also `link-form` (99e1d47;
    the same as decision 17).
  - [x] #380 `ledger.rs:341`: `Ledger::merge` is atomic (f92061d), and under memory
    exhaustion too, by reserving before any change (a44bc3c, after review).
  - [x] #380 `ledger.rs:491`: conflict line numbers count a lone CR as a line end (f92061d).
  - [x] #380 `paths.rs:165`: names that are not UTF-8 keep their invalid parts exactly, not
    through U+FFFD (9bcbbce); their valid runs are case folded as any name (5b9894d, after
    review).
  - [x] #381 `style.rs:168`: the side scan treats a YAML alias as a node (11b789b); an alias
    used as a mapping key is the anchored scalar's value (85a5000, after review).
  - [x] #381 `ledger.rs:358`: not a bug (the conflicting entry's source and line are kept);
    pinned by a test (f92061d).
  - [x] #381 `combine.rs:2490`: migrate reserves `STREAM_ROOM` per `hash` and `write` call in
    Wasm (c7d36ce; `STREAM_ROOM`'s doc says so, bea277f); no native test is possible, so
    T062's memory tests must cover it.
  - [x] #381 fuzz `migrate.rs:210`: not a bug (a `check_only` stream gives no output, as
    `migrate_bytes`); pinned by a test (475449f).
- [x] T055 P9 Files: header rewrite through `serialize.rs` (FASTA R11 escaping), checksum through
  the combine path, payload passthrough; `migrate_bytes`, `migrate_path`, push stream; gzip input.
  Done as `src/migrate/file.rs` and `src/migrate/style.rs`: `Engine::migrate_bytes`,
  `Engine::migrate_path` (returns `PathMigration`; `commit` renames the `AtomicOutput`; the
  host writes the ledger after it) and `Engine::migrate_stream` (`MigrateStream`, `hash`,
  `end_hash` giving `MigratePhase`, `write`, `finish`), all under `engine::guard`. Two passes
  (M12): pass 1 verifies the source and hashes the new coverage through `combine::Restamp`
  once the header block ends; pass 2 writes `lead + header + body` through a
  `CombineStream` that starts in its write pass and checks a keyed digest and length of the
  stripped stream (`MIGRATE.input-changed`). The written output is verified again in full
  (M10.1). Gzip and BGZF input give a plain engine output (the CLI re-encodes it, M2 and M13.3), and
  `compression` records the input's. `style.rs` scans the source header for block scalars and
  comments (M5.1 `block-scalar-requoted`, `comment-removed`, one `MIGRATE.comment-removed`
  warning). Every `MigrateError` variant (`Usage`, `OutOfMemory`, `Engine`, struct variants)
  carries an opaque `ErrorContext`, so the M9.2 error document fills `source`, `container`
  and `compression` once selection has run (T054a item 10). The module is no longer
  `#[doc(hidden)]` (T054a item 19); its public surface is documented in the module rustdoc and
  M13.1 "Public items" since 2026-12-23. After the P9 review: lines after the last header line are
  not held (T054a item 22); M3.1 step 2 is returned from `hash` once the header block ends;
  `migrate_path` reads both passes through one handle and refuses an input replaced or an
  output target that has become the input (at `create` and at `commit`); every internal error
  is tagged `migrate bug [tag]`; `MigratePhase::Write { output_bytes }`; `Compression` is in
  the vocabulary snapshot (`migrateCompression`).
- [x] T056 P9 Tests: SC-003 sweep over the valid 2.x/1.x vectors; payload identity; idempotence;
  tampered header and payload refused; ledger round trip FHR → FHP → FHGFF3; a fuzz target.
  Done: `tests/migrate_corpus.rs` (every vector of C-FROZEN, C-SOURCE and C-V100, golden
  `tests/data/migrate/sweep.json`, `FH_MIGRATE_SWEEP_BLESS=1` rewrites it; a ledger chain from
  corpus shapes), `src/migrate/file_tests.rs` (M15.1 worked example, payload identity,
  idempotence, tampering, gzip and BGZF, the stream split every way, the path variant, limits,
  the ledger round trip FHR, FHP, FHGFF3 and FHT) and `fuzz/fuzz_targets/migrate.rs`. After
  the P9 review the golden also pins need codes, warning codes and `checksum_after`, every
  migrated output is checked against `changes[]` (M10.5), the golden is not rewritten with a
  corpus missing, and the fuzz target builds valid files (so it reaches `migrated`), compares
  the stream form with `migrate_bytes` and fails on any internal error; it is in the
  scheduled `supplemental-fuzz` matrix with seeds in `fuzz/corpus/migrate/`.

## Phase 5: Bindings (P10–P12)

- [x] T060 [P] P10 C ABI 0.8 (contracts/migrate.md M13.2): `fh_engine_migrate_bytes`,
  `fh_engine_migrate_file` (paths as pointer plus length; no in-place field),
  `fh_migrated_status/output/report_json/ledger_json/diag_*`, `fh_migrated_commit`,
  `fh_migrated_free`, `fh_migrate_check_paths`, `fh_atomic_output_*`; `fh_abi_minor` 8;
  cbindgen header; README (behaviour changes: V8, R11, default profile); fault injection; smoke.
  Done in `crates/fair-bioheaders-tools-capi` (the capi README's "Migrate (ABI 0.8)" is the
  binding's contract). Choices where M13.2 left the signature open (M13.2 now lists them): `fh_migrated_ledger_json`,
  `fh_migrated_commit` and the atomic-output calls take `fh_error **err`;
  `fh_migrate_check_paths` and `fh_atomic_output_create` take the engine (for the error
  document's provenance); `fh_migrated_diagnostic_count`/`_diag_text`/`_diag_int` take a list
  (`FH_MIGRATE_DIAGNOSTICS`, `_WARNINGS`, `_SOURCE_WARNINGS`); NULL options are the
  defaults; `out_path` NULL needs `check_only` in the options (as `migrate_path`);
  `fh_migrated_ledger_json` on a `check_only` result is `FH_E_STATE` (M8.3, decision 51); every
  error but `FH_E_NULL_ARG`, `FH_E_INVALID_HANDLE`, `FH_E_STATE` and a panic in the C layer
  carries the `camelCase` M9.2 document.
  `TOOLKIT_ABI_TRANSITION: '0.8'` was set until Tools-Python required ABI 0.8
  (Tools-Python #57, `ce1f609`); cleared by the follow-up CI PR.
  After the P10 review: the ledger goes through `Ledger::rewrite_json` (a ledger this engine
  cannot write back is `bad-ledger`); `fh_migrated_ledger_json` waits for a successful commit
  of a migrated file; `FH_E_STATE` is plain text and unreadable arguments are `bad-options`
  (T054a item 29); the `camelCase` document is built from the engine's JSON value
  (`Migration::to_json_value`, `MigrateError::to_json_value`, hidden), never re-parsed;
  `fh_migrated_refused_by_limit`; `MigrateError::bad_options`, `out_of_memory` and
  `out_of_memory_after` are public; M13.2 now lists the shipped signatures.
- [x] T061 [P] P11 PyO3: `Engine.migrate(data, container, operations=None, edits=None,
  ledger=None, ...)`, `Engine.migrate_path(...)` with `.commit()`, `Engine.ledger_merge`,
  `migrate_check_paths`, `AtomicOutput`; tests.
  Done in `crates/fair-bioheaders-tools-python` (`src/migrate.rs`, the package's
  `__init__.py`, `tests/test_migrate.py`, README "Migrate (ABI 0.8)"): the M13.2 signatures,
  the M9 document as a `snake_case` dict plus `output`; `PathMigration` (`report`, `commit`,
  `ledger_merge`, `close`, context manager); `migrate_check_paths` and `AtomicOutput` take an
  optional `engine` for the error document's provenance (default `Engine()`). Errors copy the
  C ABI (T054a item 29): usage errors are `MigrateUsageError` (a `ValueError`; `code`,
  `pointer`, `document`), `bad-options` for an unknown container or an empty or NUL path;
  `MemoryError`, `OSError` and the engine exceptions carry `document`; host misuse is
  `RuntimeError` with plain text; wrong Python types are `TypeError`. `operations`, `edits`
  and `ledger` take lists (exact `int`, `float` repr, `Decimal`) or JSON text, each read as
  its own options document (`MigrateOptions::from_part_json`, M12 per part), so text that is
  not one JSON value is refused. `report_json` (on the `MigrateResult` dict and on
  `PathMigration`) is the engine's document text, unchanged, for a report file. Engine work
  runs detached. Open points: T054a items 30 to 37 (proposed answers recorded there).
- [x] T062 [P] P12 Wasm 0.12: `fh_migrate_bytes`, `fh_migrate_stream_new`, `_hash`,
  `_hash_end`, `_write`, `_finish` (the host feeds the input twice; contracts/migrate.md M13.2),
  `fh_migrate_ledger_merge`; JS `engine.migrate`, `migrateStream`; Java `FhEngine.migrate`; the
  JS and Java hosts' own atomic-write and same-file tests (M10.6); Wasm memory tests that
  cover `fh_migrate_stream_hash` and `_write` at the edge of memory (each call reserves
  `STREAM_ROOM`; two decoders plus a `Restamp` are live in pass 1); contract doc
  `specs/017-wasm-core/contracts/wasm-interface.md`; parity cases; hosts accept 0.12.
  Done in `crates/fair-bioheaders-tools-wasm` (`src/api.rs`, `src/abi.rs`, `js/`, `java/`;
  the interface contract's migrate section and 0.12 entry are the binding's contract).
  Choices where M13.2 left the shape open: the failure JSON gains a trailing `"document"`
  (the `snake_case` M9.2 document of every failed migrate call but host misuse, built in
  room sized from the error and reserved first, omitted when that does not fit) beside `"reason"` (the usage
  code); `hash_end` answers `{"progress": "write", "output_bytes": n}` or `{"progress":
  "done", "document": {...}}` and `finish` returns the document again; `finish` drops the
  data unless the status is `migrated`; the ledger merge's JSON is `{"ledger_bytes": n}` and
  its ledger's source name is `ledger`; an entry with keys other than `file`,
  `header_type`, `old`, `new` is `bad-options` (as PyO3). Error codes copy the C ABI (T054a
  item 29). JS `migrate(data, { container, operations, edits, ledger, check, label })` with
  values or JSON text spliced into one options document; `migrateStream`, `migrateChunks`,
  `ledgerMerge`; Node `migrateFile`, `checkPaths`, `AtomicOutput`. Java
  `FhEngine.migrate(container, data, optionsJson)` and the `SequenceSource` form,
  `migrateStream` (`FhMigrateStream`), `ledgerMerge`, `migrateFile`, `FhMigratePaths`,
  `FhAtomicOutput`. The M10.6 test is `js/test/migrate-atomic.test.mjs` as named, so CI and
  `npm test` also run `test/*.test.mjs`. Memory sweeps: `api-memory-10.test.js` (plain, gzip,
  gzip members; ran out inside `hash` and `write`) and `FhCoreTest` (plain, gzip), BAND
  256 KiB, no exact edge. 915 parity cases (44,607 in all, with T022c's nine). Open points: T054a items 38 to
  47 (proposed answers recorded there).
  P12 review fixes: every migrate export reserves room in proportion to its options, ledger
  and entry text before parsing them, and the error document's room is sized from the real
  error (a document may be null near full memory, `reason` stays), with sweeps of
  `fh_migrate_bytes`, `fh_migrate_stream_new` and `fh_migrate_ledger_merge`
  (`api-memory-11.test.js`, `FhCoreTest`); the entry is read with the engine's bounded JSON
  reader (duplicate or unknown keys `bad-options`); the hosts' same-file check reads the path
  as given and resolves the parent with the system (`symlinked-dir/..` is never collapsed
  lexically); `migrateFile` opens the input once, makes its temporary file only when there is
  output, refuses a check with an output and a migrating input without one.
  P12 review round 2: a ledger's source name is held once per ledger (`Arc<str>` in the
  engine's private `Origin`), not cloned into every entry (a long name over many entries
  trapped: memory grew as entries × name length while the room was linear); a stream's later
  calls reserve the options' room without the ledgers (merged once, at `stream_new`); the
  error document's room counts the message and pointer escaped exactly and their copies
  (a 1 MiB pointer's usage error carries its document from 26.5 MiB free); `memory-11` and
  `FhCoreTest` sweep long source names and run their fine pass from 0 for small fits. JS
  stats the input before opening it (a FIFO or directory is `bad-options`, never a blocked
  open; opened without blocking and checked again by `fstat`) and checks, before the commit,
  that the output is not the file opened; Java closes the input on every failure, compares
  size and times where the system gives no `fileKey` (Windows: a replacement with the same
  size and times stays undetected) and refuses a check with an output before any file is
  touched (a scan of the options' top-level `check_only`).
  P12 review round 3: a stream's later calls size their options room from the parsed
  operations, edits and label (a ledger document with `\u`-escaped delimiters in the options
  text cancelled that room and `hash` trapped at 2 to 3 MiB free); swept with memory held after
  the stream is made and after `hash` (`leaveOnly`), in both hosts.
  P12 review round 4: a number in an operation or edit is charged its source text and its
  canonical text (`Number::text_bytes_bound`, a hidden engine accessor that builds neither):
  `1.` and 900,000 zeros was counted as `1.0` and `hash` trapped at 1.13 to 1.78 MiB free;
  swept in both hosts. Each operation keeps its charge of 8 nodes and 64 bytes (9,000
  one-number additions need about 28 MiB free). JS `AtomicOutput` keeps a target's permission
  bits only (`0o777`, as the engine): never setuid, setgid or sticky.
  P12 review round 5 (no trap found): `text_bytes_bound` counts the zeros an exponent expands
  to exactly (`Number::canonical_zeros`); `9e999` was judged not expanded and under-counted.
  Expanded zeros stay at 12 bytes each per later call (19,000 `9e-1000` additions reserve
  about 290 MB, refused below that, never a trap). Follow-up for the shared phase: the
  engine's `expanded_digits` (combine) has the same edge.
  Follow-up: an output name near the file system's name limit (about 250 bytes) gives a
  temporary name `.NAME.fhmigrate-XXXXXX` that is too long (code 6, nothing touched); the
  engine's `migrate/paths.rs` names it the same way, so a shorter name is an engine-wide
  change.
- [ ] T063 `tests/shapes.rs`: migrate output identical and result documents equal modulo key
  style across PyO3, C and Wasm; ledger documents byte-identical (SC-004, contracts/migrate.md
  M14.4).
  Partly done (P12), in the Wasm crate's `tests/shapes.rs`: the M14.4 parity set's Wasm documents
  are `Migration::to_json`'s bytes and its outputs the engine's, the usage error's document
  is `MigrateError::to_json_value`, the merged ledger is `Ledger::rewrite_json`'s bytes; the
  PyO3 and C ABI sources are checked to build theirs from the same values (`to_json_value`,
  `to_json`, `camel_document`, `rewrite_json`). The Wasm crate cannot link PyO3 or the C ABI,
  so a runtime comparison of all three surfaces is a follow-up.

## Phase 6: Hosts (other repositories; one PR each)

- [ ] T070 [P] Tools-Python H1 (with David's agreement): engine required and default;
  `EngineRequiredError`; replay skipped for v1.0.0/V8; `bioheaders migrate` (exit codes
  0/1/2/3); `assess` via the engine; engine pin; plugin and Galaxy version bumps.
- [ ] T071 [P] Tools-JavaScript H2 (after JS#40): engine pin, routing, `migrate`, types,
  conformance on the v1.0.0 vectors.
- [ ] T072 [P] Tools-Java H3 (after Java#26): `core-wasm` version, routing, CLI `migrate`,
  acceptance.
- [ ] T073 [P] gff3-validator H4: extra range, FHGFF3 2.0 fixtures.
- [ ] T074 Release candidate check: Tools-Python candidate with the engine `main` build passes the
  Specification's `check_conformance.py --converter` on the #331 branch with the `v1.0.0` known
  gaps removed (local run, results posted on #330).

## Phase 7: Release (maintainer actions; P13, H5, P14)

- [ ] T080 #331 merges, v1.0.0 tagged (Specification maintainers).
- [ ] T081 P13 Bundle refreshed from the tag (digests equal to the pinned commit's; prepared flag
  cleared; expected-gap list empty); CHANGELOG; version 0.11.0; release `core-v0.11.0`.
- [ ] T082 Tools-Python 0.15.0 released.
- [ ] T083 H5 Specification pin bump and known-gap removal; reader-policy observation.
- [ ] T084 JavaScript, Java, gff3-validator releases; downstream (examples, website, Nextflow,
  Galaxy, Bioconda, `authoringRelease`).
- [ ] T085 P14 `docs/STABILITY.md` (research R-12) approved by both maintainers;
  `#[non_exhaustive]`; ABI 1.0 and SONAME `libfhcore.so.1`; Wasm interface 1.0; engine and
  toolkit 1.0.0.
