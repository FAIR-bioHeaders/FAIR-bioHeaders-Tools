# Stability promise for toolkit 1.x

**Status: takes effect at release 1.0.0.** This document states what releases 1.0.0 and later
of the toolkit promise to keep. It does not apply to the 0.x releases (engine 0.11.0 included):
while the major version is 0, any minor release may break compatibility, as the changelogs say.
It is the promise drafted as research R-12 of
[specs/020-spec-v1-support](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/pull/357)
and accepted by the maintainers on 2026-12-21; both maintainers review it again before engine
1.0.0 is tagged (spec FR-025). Tracking issue:
[FAIR-bioHeaders-Specification#330](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/330).

## What "toolkit 1.x" is

| Component | Packages | Repository |
| --- | --- | --- |
| The engine | Rust crate `fair-bioheaders-tools`; PyPI `fair-bioheaders-tools` (PyO3); the C library `libfhcore` (C ABI); the Wasm module `fhcore_wasm.wasm` with npm `@fair-bioheaders/core` and Maven `fair-bioheaders-core-wasm` | this repository |
| The Python toolkit | PyPI `fair-bioheaders` (the `bioheaders` command, the `fhr-*` commands and the `bioheaders` Python package) | FAIR-bioHeaders-Tools-Python |

Both carry the version 1.x. Tools-JavaScript and Tools-Java keep their own version numbers and
state which engine 1.x they need; this document covers them only through the engine they load.
gff3-validator and the other consumers are not covered.

"Within 1.x" below means: between any two releases with major version 1. Anything this document
does not list is not promised.

## 1. Contracts

Every released Specification contract that a 1.x release bundles stays bundled in every later
1.x release and gives the same outcome for the same bytes. New Specification releases are added
in minor releases. A Specification major that changes what raw-main selects is a toolkit major,
unless it comes with a compatibility rule (as V8 did for v1.0.0), in which case it is a minor.

Bundled consumer profiles keep their bytes once released (their digest is part of every
report's provenance); a new profile, or a new default profile, comes in a minor release and is
listed under "Behaviour changes".

## 2. Verdicts

A valid or invalid outcome changes only to fix a disagreement with the Specification's
conformance manifest. Each such change is listed in the changelog under "Behaviour changes".
Security fixes are the one other exception (section 10).

## 3. Diagnostics

- Codes are append-only: a code is never renamed, removed or reused.
- A code's rule, layer and severity never change.
- The form of its location (the JSON Pointer into the record, the header line, the byte offset)
  is stable.
- Message text is not part of the promise: it can change in any release.

The registry is `crates/fair-bioheaders-tools/src/diagnostics.rs`, checked against the committed
`diagnostics.snapshot.json`. The other closed vocabularies in machine output (statuses, layer
names, `not_run_reason` values, `migrate` reasons and change kinds) follow the same rule: values
are added, never renamed or removed. Consumers treat an unknown value as "something else".

## 4. Command line

The `bioheaders` subcommands (`convert`, `validate`, `combine`, `strip`, `verify` and its alias
`checksum`, `verify-links`, `assess`, `faidx`, `metadata`, `export-dcmi`, and `migrate` once
released), their options and their exit codes are stable, as are the `fhr-*` entry points
(`fhr-convert`, `fhr-validate`, `fhr-fasta-strip`, `fhr-fasta-combine`, `fhr-fasta-validate`,
`fhr-gfa-strip`, `fhr-gfa-combine`, `fhr-gfa-validate`, `fhr-gff3-strip`, `fhr-gff3-combine`,
`fhr-gff3-validate`) and `bioheaders-pin-audit`. Subcommands and options are added in minor
releases.

Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | valid, or the command succeeded |
| 1 | invalid, refused, or an input could not be read |
| 2 | usage error |
| 3 | the command ran, but a condition the caller asked about is not met: `migrate` needs input; `verify-links` found a recorded parent that did not match (or, with `--require-all`, could not be checked); `assess --fail-on-mismatch` found a link that did not match |
| 4 | an R13 limit outcome: an integer literal over the toolkit's digit limit, neither valid nor invalid (commands that document it) |

A command's help text names the codes it uses. A code's meaning for a command does not change
within 1.x.

`bioheaders npp` is excluded: it is a prototype (Tools#169) and is not covered until a release
note says it is no longer one.

**Deprecation.** A subcommand, option or entry point is removed only after a deprecation notice
in at least one minor release (in its help text, a warning when it is used, and the changelog),
and then only in the next major release.

**Machine output** (`--json`, `--report` and the other machine-readable documents) is versioned
by a `report_version` field in the document (R-12 wrote `reportVersion`; the existing
documents use `snake_case` keys, so the field follows them). Within one version keys
are only added; a consumer ignores keys it does not know. Removing or retyping a key, or
changing a value's meaning, is a new version of that document, and is a toolkit major.

## 5. C ABI

The C ABI 1.x is backward compatible: existing functions, signatures, result layouts and
constants keep their meaning; new functions and new enum values come in minor ABI versions.
A wrapper checks at load time that `fh_abi_major() == 1 && fh_abi_minor() >= M`, where `M` is
the minor it was built against. The Linux shared library's SONAME is `libfhcore.so.1`. (While
the ABI is 0.x, wrappers require an exact minor and the SONAME is `libfhcore.so.0`.)

## 6. Wasm interface

The same rule for the Wasm module: a host built for interface 1.x works with any module 1.y,
y ≥ x (`fh_wasm_interface_major() == 1 && fh_wasm_interface_minor() >= x`). Exports keep their
signatures, sentinels and codes; new exports come in minors. Result documents only gain fields;
hosts ignore fields they do not know.

## 7. Python and JavaScript APIs

Public names follow Semantic Versioning: a name documented in the API reference
([docs/PYTHON-API.md](docs/PYTHON-API.md) for `bioheaders`, the PyO3 module's documentation for
`fair_bioheaders_tools`, `index.d.ts` for `@fair-bioheaders/core`) is not removed or changed
incompatibly within 1.x. Names that start with an underscore are private and can change in any
release.

## 8. Rust crate

`fair-bioheaders-tools` follows Cargo's Semantic Versioning rules. From 1.0 its public enums are
`#[non_exhaustive]`, so adding a variant (a diagnostic layer, a limit kind, a status) is not a
breaking change; this closes the class of break that 0.10.0 had for exhaustive matches
(Tools#329). Public structs that are expected to grow are `#[non_exhaustive]` too.

## 9. Not promised

- Performance figures (throughput, start-up time, memory use).
- Default values of the limits: they may be raised in any release and are lowered only in a
  major release.
- The Python reader backend of `fair-bioheaders` (`BIOHEADERS_ENGINE=python`): deprecated, to be
  removed in 2.0 subject to Tools#266.
- Draft lanes: rule V7 (draft contracts, FHT drafts) and FHGM drafts.
- Platforms beyond the documented list (release/ENGINE-RELEASE.md: the wheel platforms;
  the Wasm module's Node and Java versions in its README).
- Message text (section 3).

## 10. Security fixes

A security fix may change a verdict in a patch release when the old verdict was unsafe (a file
accepted that should have been refused, for example). The advisory and the changelog say so.

## Decisions (2026-12-21)

Points where this document differs from or adds to R-12, settled under the maintainers'
standing mandate (Adam may still override):

1. **Version field**: `report_version` (`snake_case`, like `assess` reports and every engine
   result document), not R-12's `reportVersion`. Documents without a version field today
   (`validate --json`, the engine result documents) gain one before 1.0.0 (an added key).
2. **Exit codes**: described as they are. 3 already meant "a condition the caller asked about
   is not met" (`verify-links`, `assess --fail-on-mismatch`) and 4 the R13 limit outcome;
   `migrate` uses 0/1/2/3 only.
3. **Location**: this file at the Tools repository root, because `docs/` here is a
   Python-owned path (`.github/python-owned-paths.txt`). Tools-Python links to it and carries
   no copy (a Tools-Python host task, with H1).
4. **Profiles**: section 1's sentence on profile bytes and the default profile is an addition to
   R-12, from the plan's decision to keep `python` and `test-narrow` byte-identical.
5. **`bioheaders npp`** is excluded as a prototype.

## 1.0 mechanics (tracked in specs/020 tasks T085; not part of the promise)

- `#[non_exhaustive]` on the public enums and growing structs of `fair-bioheaders-tools`.
- C ABI 1.0: `fh_abi_major()` 1, SONAME `libfhcore.so.1`, wrappers switch to the `>=` minor
  check.
- Wasm interface 1.0, hosts switch to the `>=` minor check.
- A `report_version` field in every machine document (Decision 1).
- Tools-Python: link to this file from its documentation (Decision 3).
- Engine and `fair-bioheaders` 1.0.0 released together.
