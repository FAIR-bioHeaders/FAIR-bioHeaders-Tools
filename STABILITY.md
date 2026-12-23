# Stability promise for toolkit 1.x

**Status: takes effect at release 1.0.0.** This document states what releases 1.0.0 and later
of the toolkit promise to keep. It does not apply to the 0.x releases (engine 0.11.0 included):
while the major version is 0, any minor release may break compatibility, as the changelogs say.

The promise was drafted as research R-12 in
[specs/020-spec-v1-support/research.md](specs/020-spec-v1-support/research.md) and accepted by
the maintainers. Both maintainers review it again before engine 1.0.0 is tagged (spec FR-025).
Tracking issue:
[FAIR-bioHeaders-Specification#330](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/330).

**Changing this document.** Until engine 1.0.0 is tagged, it can be edited after the FR-025
review. From 1.0.0 on, it can only widen the promise, and only in a minor release. Either
maintainer may amend it with the other maintainer's review.

## What "toolkit 1.x" is

"The toolkit" means these two components.

| Component | Packages | Repository |
| --- | --- | --- |
| The engine | Rust crate `fair-bioheaders-tools`; PyPI `fair-bioheaders-tools` (PyO3); the C library `libfhcore` (C ABI); the Wasm module `fhcore_wasm.wasm` with npm `@fair-bioheaders/core` and Maven `fair-bioheaders-core-wasm` | this repository |
| The Python toolkit | PyPI `fair-bioheaders` (the `bioheaders` command, the `fhr-*` commands and the `bioheaders` Python package) | [FAIR-bioHeaders-Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python) |

The two components have separate version numbers, and both reach 1.0.0 before this promise
applies (today Tools-Python is 0.14.0 and the engine 0.11.0). From 1.0.0 each follows
Semantic Versioning on its own. The Python toolkit supports engine `>=1.0,<2`. It may ship a
patch release without an engine patch, and the engine may ship patches and minors without a
toolkit release.

Tools-JavaScript and Tools-Java keep their own version numbers and state which engine 1.x
they need. This document covers them only through the engine they load. gff3-validator and the
other consumers are not covered.

Other things in or near these repositories:

- The `fhr` distribution on PyPI (`compat/fhr`) contains no code and pins the same
  `fair-bioheaders` version. It is covered only as that pin.
- The Galaxy wrappers and the Docker images call the `bioheaders` command. They are not
  covered: what the command does is covered (section 4), how they package it is not.
- `bioheaders-pin-audit` is an advisory tool. Its entry point stays for all 1.x. Its output
  and findings are not promised.
- `bioheaders npp` is a prototype (Tools#169) and is excluded until a release note says it is
  not one.
- `bioheaders faidx` and `bioheaders metadata` are not experimental. They are covered.

"Within 1.x" below means: between any two releases of a component with major version 1.
Anything this document does not list is not promised.

**Outcome.** An outcome is the `Outcome` of an engine report (`valid`, `invalid`,
`unsupported` or `limit`) and its exit code in the command line. A verdict is the outcome
`valid` or `invalid`.

## 1. Contracts

Every released Specification contract that a 1.x release bundles stays bundled in every later
1.x release and gives the same outcome for the same bytes. This is the only promise about
outcomes. Section 2 is its one exception.

New Specification releases are added in minor releases. This is the allowed widening: a file
that cited a release the toolkit did not bundle (outcome `unsupported`) may become `valid` or
`invalid` once a minor bundles it. A Specification major that changes what raw-main selects is
a toolkit major, unless it comes with a compatibility rule (as V8 did for v1.0.0), in which
case it is a minor.

**Profiles.** A profile lists the releases a reader accepts. The default profile is `family-1`
for all of 1.x. A different default comes only in a major release. A new profile comes in a
minor release and is listed under "Behaviour changes".

- Frozen profiles keep their bytes for all of 1.x, because the profile digest is part of every
  report's provenance. These are `python` and `test-narrow`.
- `family-1` grows. Each minor release that bundles a new Specification release adds it to
  `family-1`. Growing profiles only add releases. They never change how an existing release
  is read.

## 2. Verdicts

A valid or invalid verdict changes only to fix a disagreement with the conformance manifest
(`conformance/manifest.json`) of the Specification release the toolkit bundles. Each such
change is listed in the changelog under "Behaviour changes".

- The manifest that counts is the one at the bundled Specification release. New vectors added
  in a later Specification release apply only to that release's contract.
- A correction to the manifest that flips a verdict is a patch fix.
- Vectors listed in the manifest's known gaps (`conformance/toolkit-pin.json`) are known
  differences. Fixing one is a verdict change under this section.
- Security fixes are the one other exception (section 10).
- Limit outcomes are never promised stable. Unsupported-version outcomes follow section 1.

**Limits.** The default values of the limits may be raised in a minor release. A file that
hit a limit (outcome `limit`, exit code 4) may then get a verdict. That is not a verdict
change under this section. A raise is listed under "Behaviour changes". Defaults are lowered
only in a major release. The rule covers the R13 digit limit (`MAX_INTEGER_DIGITS` in the
Python toolkit) and every engine `LimitKind` default.

## 3. Diagnostics

- Codes are append-only: a code is never renamed, removed or reused.
- A code's rule, layer and severity never change.
- The form of a diagnostic's location is stable. A location has four fields: the JSON Pointer
  into the record (`jsonPointer` in engine documents; the Python toolkit reports the same
  pointer as `json_path` in its messages), the `headerLine`, the `byteOffset` and the
  `byteLen`.
- Message text is not part of the promise: it can change in any release.

The registry is `crates/fair-bioheaders-tools/src/diagnostics.rs`, checked against the committed
`diagnostics.snapshot.json`. The module's doc comment says a code is not removed "without a
reviewed deprecation". This document decides otherwise: a code is never removed in 1.x, and
the doc comment is corrected (see the 1.0 mechanics).

The other closed vocabularies in machine output follow the same rule: statuses, layer names,
`not_run_reason` values, `migrate` reasons and change kinds, and the Python toolkit's
fallback and `assess` reasons. Values are added, never renamed or removed. Consumers treat an
unknown value as "something else". A wrapper that gets an enum integer it does not know from
the C ABI reports it as unknown and does not fail.

## 4. Command line

The `bioheaders` subcommands (`convert`, `validate`, `combine`, `strip`, `verify` and its alias
`checksum`, `verify-links`, `assess`, `faidx`, `metadata`, `export-dcmi`, and `migrate` once
released), their options and their exit codes are stable, as are the `fhr-*` entry points
(`fhr-convert`, `fhr-validate`, `fhr-fasta-strip`, `fhr-fasta-combine`, `fhr-fasta-validate`,
`fhr-gfa-strip`, `fhr-gfa-combine`, `fhr-gfa-validate`, `fhr-gff3-strip`, `fhr-gff3-combine`,
`fhr-gff3-validate`). All of these stay for all of 1.x. Subcommands and options are added in
minor releases.

Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | valid, or the command succeeded |
| 1 | invalid, refused, or an input could not be read; also an uncaught exception |
| 2 | usage error (argparse, or a command's own usage check) |
| 3 | the command ran, but a condition the caller asked about is not met: `migrate` needs input; `verify-links` found a recorded parent that did not match (or, with `--require-all`, could not be checked); `assess --fail-on-mismatch` found a link that did not match |
| 4 | a limit refusal (an R13 limit outcome): the input was stopped by a limit, so it is neither valid nor invalid. An integer literal over the toolkit's digit limit is one example ([FORMAT.md R13](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/main/docs/FORMAT.md)) |

Per command, as of this draft:

- `export-dcmi` uses 0 (exported) and 1 (rejected or failed).
- `faidx`, `metadata`, `convert`, `combine`, `strip`, `checksum`, `validate` and `verify` use
  0, 1 and 2. They return 4 when they read an integer literal over the digit limit.
- `verify-links` uses 0, 1, 2 and 3, and 4 as above. `assess` uses 0, 1, 2 and 3.
- `migrate` uses 0, 1, 2, 3 and 4. For `migrate`, 4 is any refusal decided by a `LIMIT.*`
  diagnostic (specs/020 contracts/migrate.md M9.1).

A command's help text will name the codes it uses (a 1.0 task, below). A code's meaning for a
command does not change within 1.x. Adding code 3 or 4 to a command that did not use it is a
behaviour change: it needs the notice in the deprecation rule below.

**Deprecation and behaviour changes.** A subcommand, option or entry point is removed only
after a deprecation notice, and only in a major release. The notice is in the help text, in a
warning when it is used, and in the changelog. A deprecation noted in 1.N may be removed in
2.0 only if 1.N shipped at least six months earlier. Changing an option's default is a
behaviour change and needs the same notice. Deprecation warnings go to stderr only. A
deprecation made before 1.0.0 (the Python reader backend) carries over.

**Machine output.** Each surface keeps its current key style, frozen at 1.0. This is the
default chosen on 2026-12-21. The maintainers may revisit it.

- The C ABI result JSON uses `camelCase` keys (`notRunReason`, `headerLine`, `byteOffset`,
  `jsonPointer`, `schemaSha256`) and gains a `reportVersion` field before 1.0.0.
- Wasm results and PyO3 dicts use `snake_case` keys (`header_line`) and gain a
  `report_version` field before 1.0.0. The Wasm info document is a different family. It is
  versioned by its `wasm_interface` field.
- Documents written to files, which other tools read, use `snake_case` keys and carry a
  version field, whichever host writes them. The field is `report_version`, except in the
  migrate ledger, which uses `ledger_version`. This matches the toolkit's existing
  file documents. These are the `assess` reports (`--format json`, and the
  `NAME.assessment.json` and `summary.json` files of batch mode), the `export-dcmi`
  `report.json`, the `migrate --report` document and the migrate ledger. `assess` already has
  `report_version`. `export-dcmi` has none yet. No `validate`, `verify` or `verify-links`
  command emits one: they print text.
- Options documents stay as they are.

Within one version of a document, keys are only added. A consumer ignores keys it does not
know. Removing or retyping a key, or changing a value's meaning, is a new version of that
document, and is a toolkit major.

## 5. C ABI

The C ABI 1.x is backward compatible: existing functions, signatures, result layouts and
constants keep their meaning. New functions and new enum values come in minor ABI versions.
A wrapper checks at load time that `fh_abi_major() == 1 && fh_abi_minor() >= M`, where `M` is
the minor it was built against. (While the ABI is 0.x, wrappers require an exact minor.)

The Linux shared library's SONAME is `libfhcore.so.1` (it is `libfhcore.so.0` today). On
macOS the install name carries the major, `libfhcore.1.dylib`. On Windows the DLL keeps its
name, and the wrapper's version check is the guard. See `release/ENGINE-RELEASE.md` (section
"What one release produces") for the platforms the engine releases build for.

## 6. Wasm interface

The same rule for the Wasm module: a host built for interface 1.x works with any module 1.y,
y ≥ x (`fh_wasm_interface_major() == 1 && fh_wasm_interface_minor() >= x`). Exports keep their
signatures, sentinels and codes; new exports come in minors. Result documents only gain fields;
hosts ignore fields they do not know.

## 7. Python and JavaScript APIs

Public names follow Semantic Versioning. A name in the API reference is not removed or changed
incompatibly within 1.x. Anything not in the reference is not promised. The references are:

- `bioheaders` (the Python toolkit): [docs/PYTHON-API.md in
  Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python/blob/main/docs/PYTHON-API.md).
- `fair_bioheaders_tools` (PyO3): `crates/fair-bioheaders-tools-python/README.md` is all there
  is today. There is no API reference yet; writing one is a 1.0 task.
- `@fair-bioheaders/core`:
  `crates/fair-bioheaders-tools-wasm/js/index.d.ts`.

Public: the PyO3 module `fair_bioheaders_tools` and `fair_bioheaders_tools.ABI_VERSION` (once
documented). Not public: the Python reader backend (section 9), and every name that starts
with an underscore, which can change in any release.

## 8. Rust crate

`fair-bioheaders-tools` follows Cargo's Semantic Versioning rules. From 1.0 these public enums
are `#[non_exhaustive]`: every public enum whose variants name a closed vocabulary or a kind
of failure. That is `Outcome`, `Layer`, `LayerStatus`, `NotRunReason`, `Severity`, `LimitKind`,
`Operation`, `ExportFormat`, `Kind`, `Choice`, and every `*Error` enum. Adding a variant is
then not a breaking change. This closes the class of break that 0.10.0 had for exhaustive
matches (Tools#329). The criterion for a new public enum: if a later release could add a
variant, it is `#[non_exhaustive]`. Public structs that hold report or option data
(for example `Provenance`, `Location`, `Diagnostic`, `Capabilities`) are `#[non_exhaustive]`
too. A `cargo-semver-checks` job in CI enforces the rules.

## 9. Not promised

- Performance figures (throughput, start-up time, memory use).
- Limit outcomes (section 2). The limit defaults can be raised in a minor release.
- The Python reader backend of `fair-bioheaders` (`BIOHEADERS_ENGINE=python`): deprecated, to be
  removed in 2.0 subject to Tools#266. It warns on stderr when selected (a 1.0 task).
- Draft lanes: rule V7 (draft contracts, FHT drafts) and FHGM drafts.
- Platforms beyond the documented list (`release/ENGINE-RELEASE.md`: the wheel platforms;
  the Wasm module's Node and Java versions in its README).
- Message text (section 3).

## 10. Security fixes

A fix may change a verdict in a patch release only if all of these hold:

- The old verdict accepted input that the Specification or SECURITY.md classes as unsafe.
  The two classes are parser disagreement and resource exhaustion.
- The fix is published with a GitHub Security Advisory (GHSA).
- The change is listed under "Behaviour changes" in the changelog.
- The conformance-manifest entry for the vector cites the advisory.

The change goes one way only: from valid to invalid (or to a refusal). The same rule applies
to exit codes.

## 1.0 mechanics (tracked in specs/020 tasks T085; not part of the promise)

Engine:

- `#[non_exhaustive]` on the enums and structs named in section 8, and a `cargo-semver-checks`
  CI gate.
- C ABI 1.0: `fh_abi_major()` 1. SONAME `libfhcore.so.1` in
  `crates/fair-bioheaders-tools-capi/build.rs` and in the capi README. Update the tests that
  assert `(0, 8)` (`strip_abi.rs`, `abi_harness.rs`, `writers_abi.rs`, `w6_abi.rs`,
  `migrate_abi.rs`, the container acceptance `main.rs`, and `fh_abi_minor` in
  `tests/c/smoke.c`). Set the macOS install name; decide the Windows name.
- Wasm interface 1.0.
- `reportVersion` in the C ABI result document. `report_version` in the Wasm results, the
  PyO3 dicts and the `export-dcmi` report. The Wasm info document keeps `wasm_interface`.
- The PyO3 `Engine()` default profile moves from `python` to `family-1`.
- A PyO3 API reference (section 7).
- A vocabulary snapshot test covering: the pointer and location form, statuses, layer names,
  `not_run_reason`, `migrate` reasons and change kinds, and the Python toolkit's
  `FALLBACK_REASONS` and `assess` reasons.
- Fix the `diagnostics.rs` doc comment ("without a reviewed deprecation") to match section 3.
- A rule, in the C ABI docs and the wrappers, for an unknown enum integer (section 3).
- SECURITY.md names the two unsafe classes of section 10.

Hosts (the Python toolkit, and the JavaScript and Java hosts in this repository):

- Tools-Python: the wrapper ABI check (`_engine.py`, today `REQUIRED_ABI = "0.7"` compared for
  equality) parses major and minor and accepts `major == 1 && minor >= built`.
- The JavaScript host (`crates/fair-bioheaders-tools-wasm/js/index.js`) and the Java host
  (`FhCore.java`) switch from the 0.x exact
  minor check to `major == 1 && minor >= built`, with tests for a newer minor and a
  different major.
- A test in each of the JS, Java and Python hosts that reads a result document with an extra
  unknown field, and one that reads an unknown enum value. Hosts ignore the field, and report
  the enum value as unknown.
- The Python toolkit adds `report_version` to `export-dcmi`'s `report.json`.
- A help-text audit: every command's help names the exit codes it uses (section 4).
- A deprecation warning on stderr when `BIOHEADERS_ENGINE=python` is selected. Today nothing
  warns.
- The Python toolkit's CHANGELOG adopts the "Behaviour changes" heading.
- Tools-Python links to this file from its documentation and carries no copy.
- Engine and `fair-bioheaders` 1.0.0 are released in order: the engine first, then the Python
  toolkit with its engine pin on the engine 1.0.0.
