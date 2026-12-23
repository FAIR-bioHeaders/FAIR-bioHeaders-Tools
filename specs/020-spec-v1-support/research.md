# Research: Engine and host support for specification v1.0.0

**Feature**: 020-spec-v1-support | **Date**: 2026-12-20 | **Spec**: [spec.md](spec.md)

The decisions on Specification#330, the text of #331 and Adam's rulings of 2026-12-20 are
authoritative. Each entry records how this feature makes them concrete in the engine and hosts,
why, and what else was considered. Choices this plan made where #330 did not were answered by
Adam on 2026-12-21 ([plan.md](plan.md#decisions)); the one still pending (David's confirmation of
the Tools-Python default backend) is marked **pending David**.

Code references are to Tools `main` at `153868e` (engine 0.10.0, C ABI 0.7, Wasm interface
0.10).

## R-01 Where the v1.0.0 bytes come from

**Decision**: `crates/fair-bioheaders-tools-bundles/tools/refresh_bundle.py` gains a
`--spec <checkout>` source that reads `schemas/versions.json` and the schema files of each
release from the Specification's tags (`git show <tag>:fhr.json`), plus the working tree for a
prepared release (`preRelease`). It writes `fhr-3.0.json`, `fhp-2.0.json`, `fhgff3-2.0.json`,
a `v1.0.0` release row, a `contracts` table (file → header type and contract version) and the
Specification commit. Released files already bundled must come out byte-identical (the existing
digest tests); the refresh fails otherwise.

**Rationale**: today the refresh copies the Python toolkit's pinned copies under
`bioheaders/schemas/` (toolkit 0.13.1). Those are Python-owned paths that the
`python-owned-paths` check freezes in this repository until the Tools#206 D6 cleanup, and the 3.0
contracts must not need a Python change. The Specification is the publication authority and its
tags are the source (constitution I). The `contracts` table lets V8 pick "the latest release
whose contract is M.K with K ≥ N" without parsing `schemaVersion` enums at run time (today
`current_fhr_version` reads the enum of the bundled bytes; it moves to the table).

**Prepared release**: while #331 is unmerged the bundle pins its commit and marks v1.0.0
`preRelease: true`. Release tooling (`engine_release.py check`) refuses to tag an engine whose
bundle has a prepared row (FR-002). After the tag, the refresh is rerun against the tag; a test
compares the digests with the pinned commit's, so a byte change between review and tag is caught.

**Alternatives**: copy the bytes by hand (no provenance); add them to `bioheaders/schemas/`
under the `python-path-exception` label (couples the engine to the retiring Python tree).

## R-02 Schema keywords versus native code

| #330 item / ruling | Mechanism | Engine work |
| --- | --- | --- |
| 3 non-blank (required strings, author/software/source `name`, `taxon.name`, list items, legacy `assemblySoftware` string) | JSON Schema `minLength` + unanchored class pattern | message parity only |
| 3 `minItems: 1` on author arrays, required author `name` | JSON Schema | message parity only |
| 4 `taxon.uri` required, fixed forms (six, incl. `https` OBO and NCBI Datasets) | JSON Schema `required` + `pattern` | none for validation; FHGFF3 `##species` extraction (R-07) |
| 5 R14 link pattern: printable ASCII only, first authority character not `/?#:@` | JSON Schema `pattern` (+ `format: uri`) | suppress the R14 warning where the pattern applies (R-04) |
| 6 ORCID/ROR by `nameType` | JSON Schema `allOf` of `if`/`then` | error selection for `if`/`then` (R-04) |
| 7 FHR `schema` pattern | JSON Schema `pattern` | none |
| 8 canonical checksum | JSON Schema `pattern` on root and `derivedFrom[].checksum` | one diagnostic with `check_checksums` (R-04) |
| 1 R11 error keyed to stated version | native (`family.rs`) | new code, keyed rule (R-06) |
| 9 V8 | native (`selection.rs`) | new rule (R-05) |
| 10 `$id`, R16 descriptions | schema bytes | none (the `$id` is read only by `export.rs` provenance) |
| `schemaVersion` `"3.0"`/`"2.0"` | JSON Schema `enum` | none |

**Rationale**: constitution I (the specification is the contract). Anything the bytes say, the
engine evaluates from the bytes; re-implementing a constraint natively creates a second source
that can drift from the schema. Native code is limited to rules that are not keywords.

## R-03 Regular expressions

**Facts**: the engine evaluates every schema `pattern` with `regress` 0.10.4 (ECMA-262,
`backend-pikevm`, `u` flag; `schema.rs::validator_options`), following decision 9 of
Specification#296. `patternProperties` is still compiled by the `jsonschema` crate
(`fancy-regex`), which only meets the R15 `^x-` keys. FHT 1.0 bytes already contain `(?!`
lookaheads, which `regress` accepts.

**Decision**: no regex engine change. The new patterns are lookaround-free (the non-blank class,
the anchored taxon alternatives, the R14 pattern, ORCID/ROR, the checksum class), so:

- `regress` with `u` compiles them as written; ECMA `$` without `m` matches only at the end, so
  the #264 trailing-line-feed difference cannot arise in the engine.
- They would also compile in the Rust `regex` crate and RE2 after rewriting `\uXXXX` as
  `\x{XXXX}`; a test (`tests/pattern_portability.rs`, P5) does exactly that for every pattern
  in the contracts v1.0.0 introduces (FHR 3.0, FHP 2.0, FHGFF3 2.0) and checks that the two
  engines agree on a probe set. It is a test, not a runtime path. It does not cover hosts
  whose `$` also matches before a final line feed (Python `re`, PCRE, Java
  `java.util.regex`): under them most `$`-anchored v1.0.0 patterns accept one trailing `\n`;
  only `checksum` and `seqcol_id` (`maxLength`), `schemaVersion` (`enum`) and the R15 keys
  (`propertyNames`) are guarded. The test pins that list as a known Specification gap (raised
  on #331); the engine is unaffected.
- Native checks never use a regex. Where migrate or a message needs to know whether a value is
  blank, it uses one predicate, `is_schema_space(c)`, equal to the schema class. `str::trim` and
  `char::is_whitespace` differ from it: Rust treats U+001C–U+001F as non-whitespace and U+FEFF
  as non-whitespace, the schema class counts both as space (FR-013). The test runs every code
  point U+0000–U+FFFF through the predicate and the compiled pattern.

**Family convergence**: the FHGM 0.1 `link` pattern (lookahead) stays in its released bytes; the
engine needs nothing when a later FHGM contract adopts the lookaround-free pattern, beyond
bundling it. FHT 1.0, which v1.0.0 carries over unchanged from v0.7.0, keeps four lookahead
patterns (`(?![\s\S])` on `checksum` in `derivedFrom`, `schema`, `sequencingRuns` and
`tissueIdentifier`), so it is not RE2-portable; a later FHT contract converges on the
lookaround-free forms.

## R-04 Messages and duplicate diagnostics

**Decision**:

- `schema.rs` already reproduces the Python `jsonschema` message forms (`should be non-empty`,
  `is a required property`, `does not match`) and walks `if`/`then`. The PR for each rule family
  adds tests that the v1.0.0 vectors yield one diagnostic per violation at the right pointer, and
  that `best_match` picks the `then` branch's pattern error for the ORCID/ROR case rather than an
  `allOf` wrapper.
- R4: for contracts whose checksum pattern is the canonical class, the schema `pattern` error at
  `/checksum` or `/derivedFrom/N/checksum` is replaced by the `R4.non-canonical-checksum`
  diagnostic that `check_checksums` already produces (one error, the specific code).
- R14: `link_scheme_warnings` skips a field whose resolved schema carries a `pattern` next to
  `format: uri` (the v1.0.0 link fields); the schema error stands alone. Earlier contracts have
  no such pattern on their link fields and keep the warning. They do pattern `taxon.uri` and the
  ORCID `uri`, so the skip applies only under a contract that patterns every `format: uri`
  field (FHR 3.0, FHP 2.0, FHGFF3 2.0), read from the selected contract's bytes; 2.x keeps the
  warning on those two fields too (P5).
- R15: the minor gate in `schema.rs` (`R15.extension-not-in-version`) applies only when the
  contract's `schemaVersion` enum lists more than one minor; the v1.0.0 contracts list one.

**Rationale**: SC-001 compares outcomes and warning presence; duplicate errors would not fail it
but make reports harder to read and differ between hosts that de-duplicate and those that do not.
The Python replay that keeps messages identical for the 2.x paths (Tools-Python `_engine.py`) is
not used for v1.0.0 records (R-08), so 3.0 messages are the engine's own.

## R-05 Rule V8 and the profile switch

**Decision**: in `Selector::select_record`, after V6 and before V1/V5: if the record's `schema`
parses as raw-main for FHR, FHP or FHGFF3 (either repository name), or is a V5 value (FHR), and
`schemaVersion` is a string matching `^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$` whose major is lower
than the major of the profile's current contract for that type, select the latest release in the
profile (not prepared) whose contract for the type is `M.K` with K ≥ N (from the `contracts`
table, R-01). If none exists (`"2.5"`), V1/V5 apply unchanged. `Selector::warnings` adds
`("V8", ...)` with the wording of SCHEMA-VERSIONS V8, and `engine.rs` maps it to the new code
`V8.earlier-major`. The selection result carries `rule: "V8"`.

The default profile becomes a new `family-1` profile (`currentRelease` v1.0.0, releases v0.3.0
to v1.0.0, the `fht` draft lane) in the same PR. `python.json` and `test-narrow.json` keep their
bytes, because the profile digest is part of reported provenance, and `test-narrow` proves that
V8 never widens a narrow profile (its current major is 2, so a raw-main `"2.1"` stays V1).

**Rationale**: V8 without the switch is dead code; the switch without V8 fails every raw-main 2.x
record (the reason V8 exists). One PR, one review.

**Decided** (Adam, 2026-12-21): the new `family-1` default profile; existing profiles keep
their bytes. The default profile change is visible to every host that does not set a
profile; the changelog lists it under behaviour changes. Hosts pinning `python` explicitly (to be checked in Tools-Python's `_engine.py`) keep
v0.8.0 as raw-main until they move.

## R-06 R11 keyed to the stated version

**Decision** (ruling 4, FORMAT.md R11 at `6c89838`): in `engine.rs` after the record loads, R11 for FASTA inputs takes:

- the FH header lines only (the `;~` lines the scan collected; ordinary `;` comments are not FH
  header lines and are not checked, as today);
- the raw line, not parsed values: any `>` or `@` byte after the `;~` prefix counts, including
  YAML syntax (a folded block scalar `key: >`) and YAML comments, which is what
  `record_marker_warnings` (now `family::record_markers`) already scans;
- the header type that selection (V1–V8) reports, not a type guessed from `schema`;
- the stated `schemaVersion`, read only as a string `MAJOR.MINOR` (each part `0` or a number
  without a leading zero, as FORMAT.md R11 states it); FHR ≥ (3, 0) or FHP ≥ (2, 0) compared as
  integer pairs of any size (digit length, then text);
- error `R11.raw-record-marker` (new, append-only, severity Error) when both hold, otherwise the
  existing `R11.record-marker` warning. A record that does not load, an unreadable or
  non-string version, or a header type other than FHR/FHP gives the warning.

The message names the selected header type, gives FORMAT.md R11's advice for where the
character sits (escape it in a double-quoted value; a literal block or quoted scalar instead of
a folded one; a double-quoted scalar instead of a block scalar whose content holds it; remove it
from a YAML comment) and adds "an error from FHR 3.0 and FHP 2.0; " before the FORMAT.md
citation; the warning's text is unchanged. Layer: `Family`, so
`has_error(Layer::Family)` fails validation as R17 does. A profile whose current contract of the
type predates the rule (`python`, `test-narrow`) always gives the warning, so the frozen profiles
are unchanged (P7, T043).

**Rationale**: FORMAT.md R11 keys the rule to the stated version, not to the release a reader
implements; ruling 4 fixes the type to the selected one and the comparison to numbers (so
`"10.0"` and `"3.10"` behave). A new code rather than a severity switch keeps the registry's
code → severity mapping fixed (codes are append-only, `diagnostics.rs`).

## R-07 Taxon forms and the FHGFF3 `##species` comparison

**Decision**: validation uses the bundled bytes only. `family.rs::taxon_id` (used by
`directive_warnings`) learns the forms of FHGFF3.md's native-directive table: identifiers.org
`taxonomy:<id>`, OBO PURL `NCBITaxon_<id>` (`http` and `https`), NCBI browser
`wwwtax.cgi?id=<id>`, NCBI Datasets `datasets/taxonomy/<id>/`. An ITIS `taxon.uri`
skips the comparison without the "not compared" warning, for FHGFF3 2.0 records only (for 1.x
records the existing warning stays, because those contracts did not allow ITIS).

**Update (T026b, Tools#362)**: under the FHGFF3 2.0 contract an exact ITIS URL now yields its
TSN. Two TSNs are compared (mismatch: `taxon <uri> (ITIS TSN <a>) differs from ##species
<species> (ITIS TSN <b>)`); ITIS next to an NCBI form gives a "not directly comparable" warning
even when the digits coincide (no ITIS-NCBI mapping); with no recognised identifier on one side
the "not compared" warning names both (`no NCBI Taxonomy ID or ITIS TSN found in one of them`).
Earlier contracts are unchanged.

**Rationale**: today `taxon_id` returns `None` for `NCBITaxon_9606` (the character before the
digits is `_`) and for ITIS, which would make every OBO or ITIS FHGFF3 2.0 file carry a
spurious warning. The vector `fhgff3-fhgff3v2-taxon-obo-purl` expects no warning.

## R-08 Hosts: 3.0 logic only in Rust

**Tools-Python** (`fair-bioheaders`, the package the Specification pins). Today the engine is an
optional extra and the default backend is the Python reader (`_engine.py`, `REQUIRED_ABI = "0.7"`,
`BACKENDS = ("python", "rust")`); failures are replayed through the Python reader to keep messages
identical. David's direction of 2026-12-17 on Tools#215 is that native Rust (and Rust via Wasm)
become the defaults for the next FH* versions; Python retirement stays a separate gate (Tools#266).

**Decision** (Adam, 2026-12-21; **pending David**, who asked to confirm it on
Specification#331, since the cutover is his lane): the Tools-Python release that supports v1.0.0 makes
`fair-bioheaders-tools` a required dependency and the engine the default backend. The Python
reader stays selectable (`BIOHEADERS_ENGINE=python`) with v0.8.0 semantics; when the engine's
selection for a record is v1.0.0 or rule V8, the Python reader raises a dedicated
`EngineRequiredError` ("FHR 3.0 needs the shared engine"), and the failure replay is skipped for
such records. `bioheaders migrate` is a thin argparse wrapper over `Engine.migrate`. The Python
`selection.py`, `schema_validator.py` and `bioheaders/schemas/` gain no v1.0.0 logic. The
package ships v1.0.0 byte copies (Adam, 2026-12-21) for `bioheaders-pin-audit` and the
Specification's `check_release.py --converter`; they are data, and nothing in Python validates
with them. `assess` (Python) routes
its conformance step through the engine for v1.0.0 records.

**Alternative**: keep the Python default and delegate only v1.0.0/V8 records. Smaller change, but
V8 records would then be read by the Python reader against 2.1 without the V8 warning unless
Python learns V8, which puts 3.0 logic in Python.

**Tools-JavaScript**: has its own `selection.js`, `validate.js` (ajv 8.20.0) and `registry.js`,
and pins `@fair-bioheaders/core` 0.9.0. **Decision**: bump the pin to the release that registers
v1.0.0, route validation of every record through the engine except the draft lanes the engine
does not cover (V7, FHGM drafts), and fail closed if native selection would decide a v1.0.0/V8
record. `migrate()` and a CLI subcommand over the Wasm `fh_migrate_*` exports. Types gain
`"V8"` and the new diagnostic codes.

**Tools-Java**: own `SchemaSelection.java`, `SchemaBundle.java`, networknt
json-schema-validator 3.0.9, and `SharedEngine.java` over `fair-bioheaders-core-wasm` (0.9.0;
Java#26 moves to 0.10.0 on Maven Central). **Decision**: as JavaScript; the version bump follows
Java#26.

**gff3-validator**: the `headers` extra is `fair-bioheaders >=0.7,<0.15`, and HDR-004 to HDR-010
come from `bioheaders.gff3.header_report`. **Decision**: widen the range to admit the v1.0.0
toolkit (`<2` once toolkit 1.0 promises stability), add FHGFF3 2.0 fixtures (taxon ITIS, OBO,
link pattern) to `tests/test_header.py`. As a follow-up after the toolkit release (Adam,
2026-12-21), depend on `fair-bioheaders-tools` (the engine's `header_report`) directly instead of
the full Python toolkit.

## R-09 `migrate`: behaviour, inputs and exit codes

**Inputs**: a FASTA (FHR or FHP), GFA (FHR) or GFF3 (FHGFF3) file with a header, plain or gzip;
or YAML/JSON metadata. Already-current inputs (FHR 3.x, FHP 2.x, FHGFF3 2.x) and FHT inputs:
`unchanged`, unless a ledger entry relinks a parent checksum; then the record is relinked and
restamped, status `migrated` (contracts/migrate.md M3.3). FHGFF3 files that carry FHGM models
(`x-fhgm-models`): `refused` with `MIGRATE.fhgm-carrier` until FHGM C1 is decided. FHR 1 (V6):
`refused` with `MIGRATE.unsupported-source` (no FHR 1 → 2 migrator exists).

**Precondition**: the input reads, selects (V1–V8) and is valid under its own contract, and a
file's checksum verifies. Otherwise `refused`, exit 1. Re-stamping a checksum over changed bytes
would launder a tampered file (constitution II and III). One exception: a source whose only
errors are non-canonical `derivedFrom[].checksum` values is needs-input, not refused
(contracts/migrate.md M4.1).

**Automatic changes** (each listed in the report):

| Change | Rationale |
| --- | --- |
| `schema` → `https://w3id.org/fair-bioheaders/<type>/v1.0.0` | step 2 of the migration note |
| `schemaVersion` → `'3.0'` / `'2.0'` | step 2 |
| FASTA header values with `>`/`@` written as `\x3E`/`\x40` | already what `serialize.rs` writes for FASTA; R11 |
| root checksum recomputed (the `combine` path) | step 4 |
| `taxon.uri` `https://identifiers.org/taxonomy:0…` leading zeros removed | the same identifier written in the accepted form (kept, Adam 2026-12-21). There is no `http` → `https` rule: every earlier contract requires `https`, so no valid source holds `http` (dropped 2026-12-21; contracts/migrate.md M5 A3). |
| `derivedFrom[].checksum` found in the supplied ledger → its new value | R-10 |

**Not changed automatically** (status `needs-input`, exit 3, each with a pointer and a suggested
operation): blank required values and blank list items, `metadataAuthor: []`, authors without
`name`, a missing or unlisted `taxon.uri`, an author `uri` that contradicts `nameType`, a link
outside the R14 pattern, a non-canonical `derivedFrom[].checksum` not in the ledger, and an FHR
`schema` value that is not a FAIR-bioHeaders URL (V5). For the last one the report suggests
moving the value to `relatedLink` (the migration note's advice) as an explicit `add` operation;
migrate does not do it on its own (Adam, 2026-12-21). These need
facts only the producer has (constitution IV: no invented metadata).

**Trimming**: none. Leading and trailing whitespace is valid in 3.0 (`" a "` is non-blank) and is
data. A whitespace-only value is blank and needs input; migrate does not delete it, because an
empty optional field and a removed one are different records.

**User values**: RFC 6902 operations (`add`, `replace`, `remove`, `test`) applied to the record
before the automatic changes. The CLI sugar is `--set POINTER=VALUE` (a string; `--set-json` for
other types), `--remove POINTER` and `--patch FILE` (a JSON Patch document). `--set` and
`--remove` become *edits*: pointers resolve against the record as given, `set` never inserts,
removals apply high to low, and overlapping edits are a usage error (contracts/migrate.md
M6.3). A `test` failure is a usage error. The engine API takes the operations and edits as JSON.

**Output**: `-o OUT`, or standard output. There is no in-place mode in 1.0: write to a new file,
check it, then move it over the original. `-o` is written atomically (a temporary file beside
it, then a rename). Before anything is read, the engine's paths check refuses an input, output,
report, ledger or patch path that names the same file as another (`same-file`, exit 2;
contracts/migrate.md M13.1). `--check` (dry run) exits 0, 1, 2, 3 or 4 without writing. The report
(`--report FILE` or standard error) is JSON with `status`, `changes`, `needs`, `warnings`,
`checksum.before`, `checksum.after`.

**Exit codes** (the existing `validate` convention, 0/1/2, plus 3, and 4 for a limit):

| Code | Meaning |
| --- | --- |
| 0 | migrated and valid under v1.0.0, or already at the new major (`unchanged`) |
| 1 | refused: unreadable, invalid under its own contract, checksum mismatch, unsupported source |
| 2 | usage error (bad option, bad pointer, failed `test` operation, same-file paths, ledger conflict) |
| 3 | needs input: nothing written; the report lists what to supply |
| 4 | refused by any `LIMIT.*` diagnostic (FORMAT R13; contracts/migrate.md M9.1) |

**Streaming**: for files the header is small and the payload is copied; migrate is the combine
pipeline with a different metadata step, so the existing `combine_path` and Wasm
`fh_combine_stream_*` designs carry over (two passes when a checksum is computed).

## R-10 Migration order and parent checksums

Migrating an FHR genome changes its checksum (the header is hashed), so every FHP and FHGFF3
file whose `derivedFrom[].checksum` (or FHGFF3 parent link) names the old checksum then points
at a file that no longer exists in that form.

**Decision**: migrate parents before children. A migration of a file with a checksum adds a
ledger entry `{"file": <name>, "header_type": <type>, "old": <checksum>, "new": <checksum>}` to
`--ledger FILE`. The ledger file is rewritten atomically (a temporary file beside it, then a
rename), after the output is in place (contracts/migrate.md M8.3). Migrating a derived file with `--ledger FILE` replaces each
`derivedFrom[].checksum` equal to an `old` with its `new` and lists the change. A `derivedFrom`
checksum that no ledger entry covers is left unchanged with a `MIGRATE.parent-unmapped` warning
("the parent may have been migrated; run migrate on it first and pass --ledger"). Migrate never
reads the parent itself in this slice; `verify-links` after migration checks the result.

**Alternatives**: `--parent OLD_FILE=NEW_FILE` (reads both; more I/O and paths in the API; can be
added later as sugar that builds a ledger); migrating a directory in topological order (a host
convenience, not an engine operation).

## R-11 Versions and release order

**Facts**: engine 0.10.0 (`core-v0.10.0`, 2026-12-19), C ABI 0.7 (wrappers require an exact
minor while 0.x), Wasm interface 0.10 on `main`, 0.11 in Tools#345 (FHGM evidence report),
`libfhcore.so.0`. Tools-Python 0.14.1 pins engine commit `e58c818`, ABI 0.7. The Specification
pins `fair-bioheaders` 0.12.0.

**Decision** (Adam, 2026-12-21): v1.0.0 support ships as engine 0.11.0 with C ABI 0.8 and Wasm
interface 0.12, cut from a bundle refreshed from the v1.0.0 tag; engine and toolkit 1.0.0 follow
after the hosts are updated, with the stability promise (R-12), C ABI 1.0
(`libfhcore.so.1`) and Wasm interface 1.0.

Order (ruling 6: #331 stays on its branch; spec merge, tag and engine release close together):

1. #331 revised; its head is pinned in Tools CI as the corpus `FH_SPEC_V100`.
2. Engine PRs land on Tools `main` against the pinned commit (bundle marked prepared).
3. Release candidate: engine built from `main`, all #331 vectors green, Tools-Python candidate
   green against the Specification's `check_conformance.py --converter` without the v1.0.0
   known gaps (run locally or in a Tools-Python CI job against the #331 branch).
4. #331 merges (known gaps still in place for the old pin) and v1.0.0 is tagged (`preRelease`
   cleared, DOI).
5. Same day: bundle refreshed from the tag (digest test against step 1), engine 0.11.0 released
   (PyPI, npm, Maven); Tools-Python 0.15.0 released with the engine required.
6. Specification PR: toolkit pin → `fair-bioheaders` 0.15.0, `v1.0.0` known gaps removed, the
   reader-policy receipt re-observed, the FHT draft digest rechecked.
7. JavaScript, Java, gff3-validator releases; then examples, website, Nextflow, Galaxy,
   Bioconda; `authoringRelease` → v1.0.0 (Specification maintainers).
8. Engine and toolkit (`fair-bioheaders`) 1.0.0; JavaScript and Java keep their own versions.

Between steps 4 and 5 raw-main already names the new majors while no released reader has V8; a
raw-main 2.x record fails in a pre-V8 reader for that window. Keeping the window to hours is the
reason for ruling 6.

**Alternative**: release engine 1.0.0 at step 5. It merges two decisions (v1.0.0 support and the
stability promise) and makes the first migrate API frozen on day one.

## R-12 What toolkit 1.0 promises (accepted as drafted, Adam 2026-12-21)

Toolkit 1.0 is the engine (`fair-bioheaders-tools` / `@fair-bioheaders/core` /
`fair-bioheaders-core-wasm` 1.x) and the Python toolkit `fair-bioheaders` 1.x. Tools-JavaScript
and Tools-Java keep their own version numbers and state which engine 1.x they need. Within 1.x:

1. **Contracts**: every released Specification contract a 1.0 release bundles stays bundled and
   gives the same outcome for the same bytes. New releases are added in minor versions. A
   specification major that changes what raw-main selects is a toolkit major unless it comes
   with a compatibility rule (as V8 does), in which case a minor.
2. **Verdicts**: a valid/invalid outcome changes only to fix a disagreement with the
   Specification's conformance manifest; each such change is listed in the changelog under
   "Behaviour changes".
3. **Diagnostics**: codes are append-only, a code's rule and severity never change, and its
   JSON Pointer form is stable. Message text is not part of the promise.
4. **CLI**: the `bioheaders` subcommands, their options and exit codes (0 valid/success, 1
   invalid/refused, 2 usage, 3 needs input, 4 limit outcome) and the `fhr-*` entry points are
   stable; additions in minor versions; removals only after a deprecation notice in one minor and in the next major.
   Machine output is versioned. Each surface keeps its key style, frozen at 1.0. The C ABI
   result JSON is `camelCase` with `reportVersion`. Wasm results and PyO3 dicts are
   `snake_case` with `report_version`. Documents written to files that other tools read
   (`assess`, `export-dcmi`, the `migrate --report` document and the migrate ledger) are
   `snake_case` with `report_version`, whichever host writes them. Options documents stay as
   they are (Tools#364).
5. **C ABI**: 1.x is backward compatible: existing functions, signatures, result layouts and
   constants keep their meaning; new functions and enum values in minors; wrappers check
   `major == 1 && minor >= built`. SONAME `libfhcore.so.1`.
6. **Wasm interface**: the same rule for exports and JSON fields (fields are only added; hosts
   ignore unknown fields).
7. **Python and JavaScript APIs**: public names (documented in the API reference) follow SemVer;
   underscored names are private.
8. **Rust crate**: `fair-bioheaders-tools` follows Cargo SemVer; public enums are
   `#[non_exhaustive]` from 1.0 (fixing the 0.10.0 exhaustive-match break class).
9. **Not promised**: performance figures, limits' default values (raised freely, lowered only in
   a major), the Python reader backend (deprecated, removed in 2.0 subject to Tools#266),
   draft lanes (V7, FHGM drafts), and platforms beyond the documented list.
10. **Security fixes** may change a verdict in a patch release when the old verdict was unsafe;
    the advisory says so.

## R-13 The Specification's toolkit pin

**Facts** (at `6c89838`): `conformance/toolkit-pin.json` pins `fair-bioheaders` 0.12.0, lists
`v1.0.0` under `unsupportedReleases` (the pinned toolkit must report every vector citing v1.0.0
as an unsupported version; those outcomes are not compared), keeps one v1.0.0 known gap
(`fasta-schema-raw-main-version-3-0`) and three older gaps
(`fhp-fasta-pattern-trailing-newline-canonical-parent`, `jsonld-direction-value`,
`microdata-itemref`). The same version drives the assessment-fixture job, the CEDAR toolkit test
(`fhtDraftSha256`) and the reader-policy receipt (`observations/toolkit-0.12.0.json`).
`check_conformance.py --known-gaps` fails when the toolkit gets a listed vector right.

**Decision** (Adam, 2026-12-21): its own Specification PR after the toolkit release (step 6 of
R-11): bump the version; remove `v1.0.0` from `unsupportedReleases` and the
`fasta-schema-raw-main-version-3-0` gap; re-run the three older gaps
against the engine-default toolkit (the trailing-newline gap is expected to disappear because
the engine evaluates patterns as ECMA-262; the JSON-LD and microdata ones depend on whether those
paths run in the engine) and remove those it now gets right; record a new reader-policy
observation; check that the bundled FHT draft digest is unchanged. Folding it into #331 was
rejected: it would need the toolkit released before the merge.

## R-14 Open work by other lanes that overlaps (checked 2026-12-21)

| Repository | PR / branch | Overlap |
| --- | --- | --- |
| Tools | #345 `codex/fhgm-report-326` (molikd) | takes Wasm interface 0.11; this feature takes 0.12 after it; touches `fhgm.rs`, `abi.rs`, `api.rs`, JS/Java hosts |
| Tools | #356 `mol/266-released-assessment-check` (molikd) | `rust.yml` only; rebase risk for the corpus-pin step |
| Tools | #354 `mol/rust-wasm-benchmark-fixture` (molikd, draft) | Chicory benchmark fixture; none |
| Tools | #355 `fix-348-python-nearest-tie` (Adam, draft) | number formatting; none |
| Tools | branches `codex/core060-*`, `codex/julia21-native-floor-*` | C ABI consumers (Julia); an ABI 0.8 bump needs their rebuild |
| Tools-JavaScript | #40 `codex/fhgm-report-326` (molikd) | engine delegation (T029) and FHGM; the v1.0.0 routing builds on it |
| Tools-Java | #26 `codex/java-central-010` (molikd) | moves to core-wasm 0.10.0 on Maven Central; the v1.0.0 bump follows it |
| Tools-Python | no open PRs; branches `engine-pin-0.10.0`, `p14-*` routing | the engine pin bump pattern to reuse |
| gff3-validator | no open PRs | none |
