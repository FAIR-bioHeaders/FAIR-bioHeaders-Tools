# Implementation Plan: Engine and host support for specification v1.0.0

**Branch**: `020-spec-v1-support` | **Date**: 2026-12-20 | **Spec**: [spec.md](spec.md) |
**Research**: [research.md](research.md) | **Tracking issue**:
[Specification#330](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/330) |
**Specification PR**: [Specification#331](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/pull/331)

## Summary

The engine bundles the v1.0.0 contracts (FHR 3.0, FHP 2.0, FHGFF3 2.0) from a pinned
Specification commit, evaluates their new constraints through JSON Schema, adds rule V8 and the
raw-main switch together, makes R11 an error keyed to the selected type and stated version, fixes
the FHGFF3 `##species` comparison for the new taxon forms, and gains a `migrate` operation with a
ledger for parent checksums. The C ABI (0.8), PyO3 and the Wasm interface (0.12) expose
`migrate`. Hosts take the engine and keep no 3.0 logic of their own. Engine 0.11.0 is released
from the v1.0.0 tag right after the Specification merges and tags; engine and toolkit 1.0.0, with
the stability promise of research R-12, follow.

## Technical context

- Rust 2024 workspace, MSRV 1.85, toolchain pinned (`rust-toolchain.toml`); `cargo deny`.
- `jsonschema` 0.65 (draft 2020-12) with `pattern` replaced by `regress` 0.10.4 (ECMA-262);
  formats asserted.
- Selection: `crates/fair-bioheaders-tools/src/selection.rs` (V1–V7, `Bundle`, `Profile`).
- Checks: `schema.rs` (validation, messages, R4, R15), `family.rs` (R11, R14, R17, FHGFF3
  directives), `engine.rs` (layers, `evaluate_record_mode`, `family_checks`).
- Writers: `combine.rs`, `serialize.rs` (FASTA values already escaped per R11), `strip.rs`.
- Bundle: `crates/fair-bioheaders-tools-bundles/` (`data/bundle.json`, `data/schemas/`,
  `data/profiles/`, `tools/refresh_bundle.py`).
- Bindings: `crates/fair-bioheaders-tools-capi` (ABI 0.7, `libfhcore.so.0`),
  `crates/fair-bioheaders-tools-python` (PyO3), `crates/fair-bioheaders-tools-wasm` (own
  workspace; interface 0.10 on `main`, 0.11 in #345; JS and Java hosts).
- Corpora: `FH_SPEC_V060`, `FH_SPEC_34BBE21A` in `rust.yml`, `tests/corpus/mod.rs`; a new
  `FH_SPEC_V100` pins the #331 commit, then the v1.0.0 tag.
- No change under the Python-owned paths (`.github/python-owned-paths.txt`).

## Constitution check

The Tools constitution (`.specify/memory/constitution.md`, draft 0.1.0) predates the Rust core;
its principles apply as follows.

- I (the specification is the contract): bytes come from the Specification's commit/tag with
  digests (R-01); constraints evaluated from the bytes (R-02); no engine-side taxon list.
- II (exact bytes, one reading): migrate preserves the payload byte for byte and recomputes the
  checksum through the combine path; refuses a mismatching file (R-09).
- III (fail closed): hosts fail closed rather than give a 2.x verdict for a 3.0 record (R-08);
  migrate exits 3 rather than guess.
- IV (preserve metadata): migrate never trims, deletes or invents values (R-09).
- V (compatible, small, tested): append-only diagnostics; profiles kept byte-identical; no new
  dependency (JSON Patch is a few dozen lines over `Value`; no crate needed); every PR has tests
  and independent review.

## PR breakdown (Tools)

Small sequential PRs, one rule family each. Every PR gets an independent Fable review (high-risk
engine changes, per the review tiering) and the `p14-receipt v1` block; findings are fixed in the
same PR, including low-severity ones.

| PR | Title | Depends on | Key files | Risk |
| --- | --- | --- | --- | --- |
| P0 | Planning docs (this PR) | — | `specs/020-spec-v1-support/` | — |
| P1 | Bundle v1.0.0 from a Specification checkout (prepared row, `contracts` table, `FH_SPEC_V100` corpus pin with expected gaps) | P0, #331 revised head | `refresh_bundle.py`, `data/`, `bundles/src/lib.rs`, `rust.yml`, `tests/corpus/mod.rs`, `engine_release.py` (refuse prepared) | medium |
| P2 | V8 and the raw-main switch (`family-1` profile) | P1 | `selection.rs`, `engine.rs`, `diagnostics.rs`, profiles | high |
| P3 | Non-blank, `minItems`, required author `name`: messages, pointers, shared `is_schema_space` predicate | P1 | `schema.rs`, new `text.rs` | medium |
| P4 | `taxon.uri` forms and ORCID/ROR by `nameType` (`if`/`then` error selection); FHGFF3 `##species` taxid forms and ITIS TSN comparison (T026b) | P1 | `schema.rs`, `family.rs` | medium |
| P5 | R14 link pattern: suppress the warning where the pattern applies; portability test of every v1.0.0 pattern in `regex`/RE2 syntax | P1 | `family.rs`, tests | low |
| P6 | FHR `schema` pattern and canonical checksum: one `R4` diagnostic; R15 single-minor gate | P1 | `schema.rs` | low |
| P7 | R11 keyed to the selected type and stated version (`R11.raw-record-marker`) | P2 | `family.rs`, `engine.rs`, `diagnostics.rs` | medium |
| P8 | Migrate core: record transform, JSON Patch, normalizations, `needs` report, ledger (Rust API on metadata) | P2 | new `migrate.rs`, `diagnostics.rs` | high |
| P9 | Migrate for files: header rewrite, checksum, payload passthrough, gzip input, streaming (`migrate_path`, push stream) | P8 | `migrate.rs`, `combine.rs` | high |
| P10 | C ABI 0.8: `fh_engine_migrate_bytes/_file`, `fh_migrated_*`; header, docs, fault-injection | P9 | `capi/src/lib.rs`, `include/`, README | medium |
| P11 | PyO3: `Engine.migrate`, `Engine.migrate_path` | P9 | `python/src/lib.rs`, tests | low |
| P12 | Wasm 0.12: `fh_migrate_bytes`, `fh_migrate_stream_*`; JS and Java host methods; parity cases | P9, #345 merged | `wasm/src/{abi,api}.rs`, `js/`, `java/`, `tests/parity_cases.rs` | medium |
| P13 | Release prep 0.11.0: bundle from the v1.0.0 tag, CHANGELOG (behaviour changes: V8, R11, default profile), notices | all above, v1.0.0 tag | `bundles/data/`, `crates/CHANGELOG.md`, `Cargo.toml` | low |
| P14 | Stability promise document and 1.0 mechanics (`#[non_exhaustive]`, SONAME `.so.1`, ABI/Wasm 1.0 check rule) | P13 released, maintainer approval | `docs/STABILITY.md`, `capi`, `wasm` | medium |

**Parallel lanes** after P1 merges: P2, P3, P4, P5, P6 can run at once (separate functions; they
meet only in tests and `diagnostics.snapshot.json`, which is append-only and rebases trivially).
P7 and P8 start after P2. After P9: P10, P11, P12 in parallel. Host work starts against a
`main` build after P9 and switches to the released 0.11.0.

**Corpus gaps during the sequence**: P1 adds the #331 corpus with an explicit expected-gap list
(vector id → owning PR). Each PR removes its entries; the test fails if a listed vector passes,
as the Specification's `--known-gaps` does. P13 requires the list to be empty.

## Host PRs

| Repository | PR | Depends on | Content |
| --- | --- | --- | --- |
| Tools-Python | H1 | engine `main` build after P9; David's confirmation of decision 1 | engine required and default; `EngineRequiredError` and no replay for v1.0.0/V8; `bioheaders migrate`; assess via engine; plugin skill and Galaxy `@TOOL_VERSION@` bumps; release 0.15.0 after engine 0.11.0 |
| Tools-JavaScript | H2 | engine 0.11.0 on npm; JS#40 merged | `@fair-bioheaders/core` pin; route v1.0.0/V8 to the engine; `migrate`; types (`"V8"`, new codes); conformance run on the v1.0.0 vectors |
| Tools-Java | H3 | engine 0.11.0 on Maven Central; Java#26 merged | `core-wasm` version; `SharedEngine` routing; `migrate` in the CLI; acceptance on the v1.0.0 vectors |
| gff3-validator | H4 | Tools-Python 0.15.0 | `headers` extra range; FHGFF3 2.0 fixtures (ITIS TSN comparison per T026b, OBO, link pattern); follow-up: depend on the engine directly (decision 8) |
| Specification | H5 | Tools-Python 0.15.0 on PyPI | `toolkit-pin.json` version; remove `v1.0.0` from `unsupportedReleases`, the `fasta-schema-raw-main-version-3-0` gap and any older gaps the engine now fixes; new reader-policy observation; FHT draft digest check |

H1–H4 can run in parallel once their engine dependency is released.

## Release plan

See research R-11 for the order and R-12 for the 1.0 promise. In short: #331 revised and pinned →
P1–P12 on `main` → release candidate checked against the #331 branch → #331 merges and v1.0.0 is
tagged → same day: P13, engine 0.11.0 published (PyPI, npm, Maven), Tools-Python 0.15.0 → H5 pin
bump → H2–H4 → downstream (examples, website, Nextflow, Galaxy, Bioconda, `authoringRelease`) →
P14 and engine/`fair-bioheaders` 1.0.0 once the hosts are updated. Publishing and tagging are maintainer actions; this plan does not
authorize them.

## Gates (each engine PR)

```bash
cargo fmt --all --check
cargo clippy --workspace --exclude fair-bioheaders-tools-python --all-targets --locked -- -D warnings
FH_REQUIRE_CORPUS=1 cargo test --workspace --exclude fair-bioheaders-tools-python --locked
cargo test -p fair-bioheaders-tools-capi --features fault-injection --test fault_injection --locked
cargo deny check
# Wasm workspace (P12): wasm.yml (native cases, module, Node 20/22/24, Chicory on Java 17/21)
# PyO3 (P11): maturin build + crates/fair-bioheaders-tools-python/tests
```

Local runs use `CARGO_TARGET_DIR=~/.cache/p14impl/v1engine-target`, `CARGO_BUILD_JOBS=4`,
never `/tmp`.

## Risks

- **#331 can still move** after `6c89838` (review rounds before merge). P1's pin and expected-gap
  list make a change visible, and P3–P6 are tests over the bytes, so re-pinning is cheap. P13
  must re-check digests against the tag.
- **Window without V8.** Between the #331 merge and engine 0.11.0, pre-V8 readers fail raw-main
  2.x records (R-11). Mitigation: candidate ready before the merge; release the same day.
- **Default profile change** is a behaviour change for every host that does not pin a profile
  (R-05); called out under "Behaviour changes" in the changelog.
- **Tools-Python default backend**: Adam decided engine-default; David's confirmation on #331 is
  pending (his cutover lane, Tools#215). If the Python default
  stays, the alternative in R-08 needs V8 handling in Python, contrary to "3.0 logic only in
  Rust".
- **ABI 0.8** breaks exact-minor wrappers (Python, R, Julia, Perl) until rebuilt; coordinate with
  the `codex/core060-*` and Julia lanes.
- **Wasm interface numbering** depends on #345 merging first; if it does not, P12 takes 0.11.
- **Message parity**: `if`/`then` and `allOf` error choice in `schema.rs` is the most likely place
  for a duplicate or misplaced diagnostic (R-04).
- **Migrate laundering**: a bug that recomputes a checksum for a tampered file would be a
  security issue; P9's tests include tampered payload and header cases and the fuzz targets gain
  a migrate target.
- **FHGM on FHGFF3 2.0 carriers** stays not-run until C1 is decided; FHGM users who move to
  FHGFF3 2.0 lose model checks until then.

## Decisions

Adam's answers of 2026-12-21 to the twelve open questions of the first draft:

| # | Question | Decision |
| --- | --- | --- |
| 1 | Tools-Python backend for v1.0.0 | The engine is the required, default backend. **Pending David**: he asked to confirm it on Specification#331 (the cutover is his lane, Tools#215). |
| 2 | Engine versions | 0.11.0 now for v1.0.0 support; 1.0.0 after the hosts are updated. |
| 3 | What "toolkit 1.0" covers | The engine and `fair-bioheaders`. Tools-JavaScript and Tools-Java keep their own versions. |
| 4 | Stability promise (research R-12) | Accepted as drafted. |
| 5 | Default consumer profile | New `family-1` default; `python` and `test-narrow` keep their bytes. |
| 6 | Migrate normalizations | Keep the identifiers.org leading-zero normalization (the `http` → `https` rule was dropped later the same day: no valid source can hold `http`). Moving a non-FAIR-bioHeaders FHR `schema` value into `relatedLink` is dropped: it is reported as needs-input, with the `add` operation suggested. |
| 7 | v1.0.0 schema copies in Tools-Python | Shipped (data for pin audit and `check_release.py --converter`; only the engine validates). |
| 8 | gff3-validator | Direct engine dependency, as a follow-up after the toolkit release. |
| 9 | Toolkit pin swap | Its own Specification PR after the release (H5). |
| 10 | Standalone Rust CLI | Not now. |
| 11 | FHGM carrier C1 | With David, on #330. |
| 12 | Migrating FHR 1 records | Out of scope. |

Still open: David's confirmation of decision 1; C1.
