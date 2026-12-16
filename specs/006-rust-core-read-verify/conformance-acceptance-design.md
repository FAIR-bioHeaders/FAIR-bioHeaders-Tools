# Shared conformance, precision and per-wrapper acceptance design

Maintained design for [Tools #208](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208).
This document consolidates the Phase-0 design record
([#208 comment 7172955174](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7172955174)),
the maintainer decisions
([7173760488](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7173760488),
[7284799434](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7284799434))
and the staged NPP/MP regression handoff
([7247922187](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7247922187))
into the repository so the acceptance criteria have a durable home.

**Status: design.** Nothing here implements, releases, adopts or deploys.
Contracts and corpora stay owned by FAIR-bioHeaders-Specification; the Rust core
stays in this repository; each wrapper stays in its own repository. A passed
build is not publication evidence, and a wrapper agreeing with the core is not
independent correctness.

## 1. Scope and authority

| Surface | Owner | Role in this design |
| --- | --- | --- |
| Contracts, corpora, conformance manifests | FAIR-bioHeaders-Specification | Sole source of expectations; never regenerated from implementation output |
| Rust core (`crates/`, `specs/006+`) | FAIR-bioHeaders-Tools | L1 spec→core acceptance; Rust/Cargo primary tests |
| Python wrapper/application | FAIR-bioHeaders-Tools-Python | L2/L3 native Python acceptance; PyPI candidate checks |
| R wrapper | FAIR-bioHeaders-Tools-R | L2/L3 native R acceptance; CRAN candidate checks |
| Julia wrapper | FAIR-bioHeaders-Tools-Julia | L2/L3 native Julia acceptance; General candidate checks |
| Perl wrapper | FAIR-bioHeaders-Tools-Perl | L2/L3 native Perl acceptance; CPAN candidate checks |
| JavaScript | FAIR-bioHeaders-Tools-JavaScript | WebAssembly consumer of the shared engine for async read/validate/verify/strip (`@fair-bioheaders/core`, spec 001 at `e5b52cb6`); optional draft lane, FHGM model checks and C3 parent-link check staged in JavaScript; the retained JavaScript reference is a supplemental differential only |

## 2. Criterion-to-evidence matrix

Every #208 acceptance criterion is mapped to a maintained document, an
authoritative fixture or receipt, an owning repository and a required check.
"Maintained document" means a repository file or a dated issue/PR record that is
the durable home for that requirement. Artifacts that do not exist yet are
labelled **planned** and name the owner and the future check.

| # | #208 criterion | Maintained document | Authoritative fixture / receipt | Owning repo | Required check |
| --- | --- | --- | --- | --- | --- |
| 1 | Immutable corpus identity by tag/commit/digest | This doc §3; #208 design §1 | C-FROZEN `v0.6.0` manifest sha256 `cdbb79b1…`; C-SOURCE `34bbe21a` manifest sha256 `7c10fb83…`; C-POLICY `b42d9c54…` | Specification | Every runner verifies manifest digest and count before running; receipt records both |
| 2 | Independent spec→core, core→binding, installed-package layers | This doc §4; #207 design §2 | Spec manifests; **planned** Tools-owned frozen language-neutral binding-contract vector file (#207 §2); installed-package receipts | Tools + each wrapper | L1 `cargo test`; L2 native wrapper suites; L3 clean-environment installed runs |
| 3 | Inventory goldens, retired predicates, parser differentials, compressed negatives | This doc §5; #208 design §7; #208 comment 7247922187; research.md R1 | Frozen fixture bytes; retirement crosswalk `c648601b…`; `crates/fair-bioheaders-tools/tests/targeted.rs` (`gzip_members_padding_and_trailing_data`, `R1.gzip-truncated`, `R1.gzip-crc-mismatch`); Spec R3 compressed tamper vector; `tests/npp_report_test.py:217` selected-schema provenance; YAML parser differential inputs + planned `supplemental-yaml-pyyaml` job; foreign-helper inventory (this doc §10) | Specification + Tools + wrappers | Digest/count gate; supplemental differential jobs; no frozen byte rewritten |
| 4 | Preserve SHA-512/256, YAML R8/R11/R12/R13, V1–V7, format, date/URI/regex, integral numbers, family predicates | This doc §6; #207 design §4/§5 | Spec conformance vectors incl. `fasta-nan-vital-stats`, `fasta-infinity-vital-stats`, `fasta-extension-nan`; R8/R11/R12/R13 vectors; V1–V7 selection vectors | Specification + Tools | L1 core vectors decided against Spec expectations; L2 binding-contract vectors |
| 5 | R `2^53-1` precision boundary; Python/Julia exactness | This doc §7; #207 design §4; decisions 9 and 12 | R profile `consumer_exact_integer_bits = 53`; #207 §4 boundary table; **planned** R#28/Julia#20 native precision tests (R #45 and Julia #34 are installed qualification receipts, not precision evidence) | Tools-R, Tools-Julia, Tools-Python | Native precision/representation tests and installed acceptance in each wrapper |
| 6 | FHT/native FHGM, older releases, model-vs-header, unsupported serializations | This doc §8; #208 design §4; consumer profile table (this doc §8.6) | Bundled schema registry; FHT `v0.7.0` lane manifest `23868270…`; FHGM model contracts | Tools + Tools-Python + each wrapper | Profile-selection tests; conformance lanes; no automatic wrapper repin |
| 7 | Named NOT_RUN, per-format counts, receipts, missing/zero/skipped guards, review/merge gates | This doc §9; #208 design §6 | Receipt field list (this doc §9); named NOT_RUN reasons; #208 design §6 | Tools + wrappers | Native guards fail on zero tests/vectors, undeclared skips, count mismatch, missing receipt |
| 8 | Native-language CI rule as an acceptance gate | This doc §10; Specification #296 native-language rule | Wrapper CI workflows (Tools `.github/workflows/rust.yml`, `engine-python.yml`; wrapper repos' native jobs) | Each wrapper | Primary native jobs required; foreign helpers supplemental only |
| 9 | Primary acceptance through each installed binding and native values/errors | This doc §4/§10; #208 design §3/§5 | Installed-package receipts (Python#2, R#29, Julia#21, Perl#2); byte/ownership/error/panic cases | Each wrapper | Clean-environment installed run; no source tree on the load path |
| 10 | Permit Rust calls, native build, transport; differentials supplemental; migrate foreign helpers | This doc §10; #208 design §3/§7; decisions 15 and 16 | Foreign-helper inventory (this doc §10); reader-policy diff (research.md R10) | Tools + wrappers | `supplemental-*` jobs non-required; native checks land in the same PRs that demote foreign jobs |
| 11 | Perl as a native wrapper acceptance target | This doc §10/§11; Perl#1 design; decision 13 | Perl#1 mapping; pinned specification-owned expectations; **planned** Perl profile data | Tools-Perl | `prove`/Test2 against the installed distribution and actual binding |
| 12 | Perl-native conformance, provenance, counts, receipts, guards | This doc §11; #208 design §6 | **planned** Perl receipt and TAP aggregator | Tools-Perl | Perl-native guards; no foreign driver or Rust-only suite decides |
| 13 | Perl byte/UTF8/NUL/length, ownership/release, error/panic, exact-number cases | This doc §11; #207 design §3/§5 | Perl#1 byte/ownership/error mapping | Tools-Perl | Perl-native tests; no Perl FH semantic implementation |
| 14 | Native acceptance for docs/examples and PyPI/CRAN/General candidates | This doc §10; Python#3/#4, R#30/#31, Julia#22/#23 | **planned** installed candidate and release checks: native provenance, counts, receipts and missing-test guards (not only documentation runners) | Each wrapper | Python doctest/pytest; R `R CMD check` examples/vignettes; Julia Documenter; Perl `Test::Pod`; package build ≠ publication |

## 3. Corpus identities (recorded; recheck at implementation)

| Corpus | Identity | Counts |
| --- | --- | --- |
| **C-FROZEN** v0.6.0 shared suite | Tag object `ab7e3ddd…`, commit `0ae18b00…`; `conformance/manifest.json` sha256 `cdbb79b1fbfda52b27a9f54b73d3bae1efb662efcbb4c41ba02b9e3be40a51e1` | 291: 119 valid, 172 invalid |
| **C-SOURCE** shared source corpus | Spec `34bbe21a`; manifest sha256 `7c10fb83bbac5c5739240bff695e5469730ac26a066a51a44d5275598b2df3f6` | 319: 127 valid, 192 invalid; 80 retired; 5 `unsupported-version`; 2 `R14` warnings |
| **C-POLICY** reader-policy cases | Spec `34bbe21a`; `conformance/reader-policy/cases.json` sha256 `b42d9c54…` | 64 cases |
| **C-FHT** FHT v0.7.0 lane | Spec `34bbe21a`; manifest sha256 `238682707a799c274b24388159d392e74c42d16ef96593b49bb483db3f642e3a` | `sourceCount` 93 |
| **C-HIST** retirement crosswalk | `conformance/reader-policy/retirement-crosswalk.json` sha256 `c648601b…` | 30 valid, 48 invalid |

Rules: expectations come only from the Specification manifests; C-FROZEN and
C-SOURCE are distinct; every runner verifies the manifest digest and count
before running. On C-FROZEN the Phase-1 engine runs 228 vectors and records 63
`NOT_RUN(outside-engine-scope)`; on C-SOURCE it runs 254 and records 65. These
splits are derived from the manifests, never hard-coded.

**Reader-policy pin (decision 15).** Core L1 reader-policy tests adopt
`34bbe21a`. The prerequisite written diff is recorded in
`specs/006-rust-core-read-verify/research.md` R10: the `conformance/reader-policy/`
tree is byte-identical at `9b5269de`, `6dee4c8b` and `34bbe21a` (equal git blob
and tree ids), so there is nothing further to account for. Each consumer keeps
its own pin until its own acceptance and repin; the settled core pin is not a
blanket consumer repin.

## 4. Three acceptance layers (kept separate)

| Layer | Question | Oracle | Owner / language |
| --- | --- | --- | --- |
| **L1 spec→core** | Does the Rust core implement the Specification? | Spec manifests and policy cases at pinned digests, plus Tools-owned targeted vectors whose expectations cite a Spec line | Tools, Rust/Cargo |
| **L2 core→binding** | Does each binding project the core faithfully with native values, errors and ownership? | (a) the same Spec corpora decided against Spec expectations; (b) a **planned** frozen language-neutral binding-contract vector file (#207 §2); (c) byte/ownership/error/panic cases | Each wrapper, native language |
| **L3 installed package/platform** | Does the installed artifact work on each promised platform? | L2 suites run from the installed package in a clean environment; installed engine/ABI/bundle/profile identity asserted. The December 1 registry amendment requires **distinct clean installed Cargo crate/CLI evidence** for the Rust crate, separate from Python/R/Julia/Perl binding evidence | Each wrapper's package issue; Rust crate release (#210); platforms owned by #210 |

Wrappers agreeing with each other through one engine is L2 evidence, never L1.
Tools-JavaScript consumes the shared engine through the published
`@fair-bioheaders/core` WebAssembly package (spec 001, Tools-JavaScript PR #36 at
`e5b52cb6`) for asynchronous reading, validation, checksum verification and
stripping; its rule-V7 draft lane, FHGM model checks and C3 parent-link check
remain staged in JavaScript. The retained JavaScript reference (`src/js-reader.js`)
runs a supplemental core-vs-JS differential; it is not a fallback.
Cross-compiling, building or importing a package is not L3.

## 5. Goldens, retired predicates and differentials

- Frozen fixture bytes and expectation baselines are never rewritten to make a
  new engine pass. Retired predicates and canonical counterparts are accounted
  in the retirement crosswalk, not deleted.
- Parser differentials and compressed-input negative controls stay in the
  inventory: `crates/fair-bioheaders-tools/tests/targeted.rs` for **gzip**
  padding/trailing data, `R1.gzip-truncated` and `R1.gzip-crc-mismatch` (these
  construct ordinary gzip members, not BGZF blocks); the Spec R3 compressed
  tamper vector; `tests/npp_report_test.py:217` for selected-schema provenance;
  BGZF carriage is covered by the Spec `fasta-bgzf`, `gfa-bgzf`,
  `fhp-fasta-bgzf` and `fhgff3-bgzf` valid vectors, not by BGZF-specific
  negative tests; and the YAML parser differential with its planned
  `supplemental-yaml-pyyaml` job (research.md R1).
- Foreign-language acceptance helpers to migrate are inventoried in §10. They
  are moved into the owning wrapper's native language in the same PRs that
  demote them (decision 16), or relabelled `supplemental-*` and made
  non-required.

## 6. Semantics the core must preserve

- Exact SHA-512/256 coverage over the (decompressed) file bytes, excluding the
  root-level checksum line **and its terminator**. This byte-coverage rule
  applies to the sequence carriers (FASTA, GFA, FHP FASTA, FHGFF3); in JSON-LD
  and microdata the checksum is an ordinary metadata value, not a coverage
  exemption. Digest is base64(SHA-512/256), not truncated SHA-512 or SHA-256.
- YAML R8/R11/R12/R13 scalar rules, including exact integers and the
  finite-number rule; V1–V7 version selection; JSON Schema `format` assertions;
  date, URI and regex behavior; integral numbers; family predicates that sit
  outside JSON Schema.
- Compressed input: gzip and BGZF are read as decompressed bytes; a truncated
  trailer or late metadata line is rejected, not silently accepted.

## 7. Precision and the R13 normative artifact

**Accepted dispositions (decisions 9 and 12).**

- **R metadata integers with `abs(n) > 2^53−1`**: an explicit `bh_precision`
  warning that keeps the exact text, plus a lossless return mode
  (`attr(record, "bh_exact")`; `options(bh.integers = "integer64" / "character")`).
  This is the disposition for record integers generally. Boundary checks:
  `2^53−1` (no warning), `2^53` and `2^53+1` (warning), and the negative boundary.
  R #45 and Julia #34 are installed qualification receipts; they do not by
  themselves establish native precision behavior.
- **R FHT C1 counts above `2^53-1`**: a structured `Limit` /
  `LIMIT.consumer-integer` outcome. This is the C1-specific boundary, not the
  disposition for every large R metadata integer.
- **Julia**: exact `BigInt` beyond `Int64`; resource limits and internal errors
  are separate outcomes from invalid input (decision 9 item 2).
- **Python**: exact `int`; deterministic `uri` enforcement on every install and
  ECMA-compatible `pattern` (decision 9 items 3–4).
- **Perl**: `IV`/`UV` or `Math::BigInt` depending on `$Config{ivsize}`.
- **R binding route**: extendr/safe Rust, not the C ABI (decision 7; #207).

Each disposition needs its own regression vector and independent review before
cutover (R#28, Julia#20, Python#1).

**R13 normative artifact (decision 10).** Decision 10 settled the semantics:
integer literals stay exact; binary64 overflow rules apply on the floating-point
path; a documented resource limit may still apply to integer size. The
authoritative Specification clarification and the `>309`-digit vector are
**not** present in the repository. Inspected Specification `main` at
`15d99cf4ac6a94891f05b6ce6c2bd6f470caa4f8`: `conformance/manifest.json` contains
the R13 NaN/infinity negatives `fasta-nan-vital-stats`,
`fasta-infinity-vital-stats` and `fasta-extension-nan`, but no `>309`-digit
vector; `docs/FORMAT.md` still carries general finite/overflow wording rather
than the exact-integer / binary64 clarification. The huge-integer case therefore
remains `NOT_RUN(spec-undecided)`, and no engine or wrapper may count it as a
pass. Existing R13 NaN/infinity coverage is unaffected.

**Owner and supply.** The Specification owner (Adam, with the #208 R13 handoff)
must supply the separately reviewed normative clarification and the
`>309`-digit vector, or record an explicit alternative authority.

**Does this block design closure?** No. #208 criterion 4 requires the design to
preserve R13, and criterion 7 requires named `NOT_RUN` outcomes with receipts
and guards. The maintainer comment conditions closure on the rest of the design
being complete. The runtime/wrapper huge-integer case stays `NOT_RUN` until the
artifact lands; that is a residual routed to the Specification owner, not a
missing design row.

## 8. Downstream behavior the cutover must preserve

These are concrete acceptance examples, not new scope. Each maps to existing
open ownership.

### 8.1 NPP revision-bound export and JATS

- The article table and its download are generated together; the download is
  parsed from the approved table's microdata, never scraped from visible cell
  text or substituted with an unrelated stored original (plugin #17, #23).
- Export is bound to the exact approved table/source/context/profile revision;
  changing any of them invalidates the verification, approval, table/download
  and badge evidence, and stale/cached downloads are refused (plugin #22
  attachment boundary; #23).
- Metadata-only export invents no checksum; a file-bound header requires the
  actual sequence bytes and computes the real SHA-512/256 over them; the two are
  never conflated (Tools #244 receipt: 136 passed, 14 export tests,
  no-fallback control).
- Actual Janeway rendering/JATS-to-HTML attribute preservation is a separate
  acceptance gate from source-fragment success. JATS byte-parity across journal
  and preprint surfaces is an executed **offline harness** invariant, not
  production rendering. The corrected `0.1.1` mapping profile stays
  `adoption-pending` / `official:false` until David's dated acceptance
  (Spec #292, #249).
- Design requirement: L2/L3 acceptance for this lane must include
  revision-binding, invalidation, no-invented-checksum, no-silent-fallback and
  rendered-attribute checks, with the host-access prerequisite named when a real
  Janeway instance is unavailable.

### 8.2 microPublication byte integrity and parent identity

- MP-4 stays frozen: no extraction, hashing, rebuilding, repinning or
  parameterization of the kit; digest parent matching proves exact candidate
  identity, not derivation (Spec #293).
- Parent identity is answered by recomputing each supplied parent's SHA-512/256
  through the full family pipeline and comparing exact strings (Tools #214 /
  #229). A recorded `derivedFrom` claim that cannot be compared is a
  type-distinct `NotChecked` / `NotRun` state, never a pass. `require_all`
  changes the **aggregate** to `Fail` when a recorded claim is `NotChecked`; it
  does not change that claim's verdict, and zero claims remain aggregate
  `NotRun`. P2/P3 corrections in #241/#243: only digest-bearing parents are
  compared, `ComparedNoMatch` is distinct, and an unchecked accessor is provided.
- Design requirement: L1/L2 vectors must cover byte-exact integrity, gzip/BGZF
  transport, parent identity by recomputed digest, and the distinct
  pass/fail/not-checked/not-run outcomes, with no frozen MP-4 byte touched.

### 8.3 Galaxy Pearson input preservation and integrity reports

- The native `pearson_fasta` author round trip is one command with fail-closed
  gates and a machine-readable receipt (Tools #284). The nine gates
  (`G1_sniff_pearson_fasta`, `G2_generated_yaml_incomplete_until_combine`,
  `G3b_generated_metadata_combines_and_verifies`, `G3_combine_golden_bytes`,
  `G4_no_silent_conversion`, `G5_tamper_report_vs_job`,
  `G6_strip_recovers_original`, `G6_output_extension_fasta`,
  `G7_gxwf_imports`) passed in the **synthetic CI** run at `974b834`; the
  optional learner leg is separate and was not part of that run.
- The Pearson gate proves that verify consumes the original headed dataset
  (no silent conversion). Native Pearson conversion can strip headers before
  tool execution, so tests must exercise the actual job-input bytes. A
  completed job can still contain a `FAILED` integrity report, which is a
  result, not a pass.
- Design requirement: L2/L3 acceptance for Galaxy lanes must test real
  job-input bytes, prove the original headed dataset reaches verify, and treat
  integrity report outcomes as explicit pass/fail/not-run states.

### 8.4 Reusable qualification receipts, split by consumer

- **R #45**: native Windows/Rtools qualification for the packaged Rust lane,
  12/12 native cases and 18/18 CI, with exact archive and compiler identities.
- **Julia #34**: installed-package acceptance, 13/13 cases and 91/91 assertions,
  archive sha256 `bd6ecf97…`, payload-tamper and not-checked controls.
- **Janeway candidate**: published engine `fair-bioheaders-tools` 0.5.0 /
  ABI 0.5 with the **source-built** compatible toolkit `598d3a9`
  (`5bfe551` acceptable) and landed plugin `70248a8` (Tools #244 receipt).
- **Nextflow**: #51 tested the 0.13.1 baseline and marked the native Rust CLI
  `NOT_RUN`; #52 qualified a launcher built from a different Tools commit. These
  are not the same pair as the Janeway candidate.
- **gff3-validator #48**: source-built parity and the later malformed-
  `derivedFrom` **source fix**; published-package support is separate.
- Design requirement: L3 acceptance reuses these receipts where they answer the
  question and fills only the missing installed checks. No single pair is
  established across all consumers; each consumer's installed acceptance is
  claimed only for the artifact identities it actually exercised.

### 8.5 Staged NPP/MP regression inventory

Mapping required by the maintainer handoff
([7247922187](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7247922187)).
Each family maps to its Rust API, original fixture/test/source revision,
independent expectation, native installed-wrapper check and consumer receipt.
Cells marked **planned** do not exist yet and name the owner.

| Family | Rust API | Fixture / test / source revision | Independent expectation | Native installed-wrapper check | Consumer receipt |
| --- | --- | --- | --- | --- | --- |
| Shared-capture binding and mutation/identity failures | NPP report capture (**planned** Rust port) | `tests/npp_report_test.py` at `982c2e22c4c00856b61ced3a470af477dae39e89`: shared-capture ABA (`:444`), option-shaped-parent refusal (`:285`), initial identity mismatch (`:492`), launch failure (`:516`), FIFO (`:585`), timeout (`:651`), malformed candidate (`:716`) | structured input-error, layers retained, bounded runtime, no capture race | **planned** Rust NPP report tests + installed Tools-Python NPP lane | existing Python receipt at `982c2e22…`; Spec #292 |
| Compressed/CRC behavior and record-aware provenance | core gzip/BGZF reader | Tools `crates/fair-bioheaders-tools/tests/targeted.rs` (`gzip_members_padding_and_trailing_data`, `R1.gzip-truncated`, `R1.gzip-crc-mismatch`; ordinary gzip, not BGZF); Spec R3 compressed tamper; Spec `fasta-bgzf`/`gfa-bgzf`/`fhp-fasta-bgzf`/`fhgff3-bgzf` carriage vectors; `tests/npp_report_test.py:217` selected-schema provenance | decompressed bytes hashed; truncated gzip trailer and CRC failure rejected; BGZF carriage reads; selected-schema digest distinct from registry digest | Rust L1 vectors; wrapper native conformance | Tools `targeted.rs` receipt; G1 SC-007 covers memory/decompression limits only |
| Independent layers / unchecked / NOT_RUN / exit outcomes | `Report` layers; `verify_parent_links` | Spec manifests; #207 §2 | schema/integrity/parent/biological/external separate; `NotChecked` distinct | wrapper native tests | Tools #229 receipt |
| Special-file / option / timeout / launch / malformed-candidate safeguards | NPP report/CLI options (**planned** Rust port) | `tests/npp_report_test.py` at `982c2e22c4c00856b61ced3a470af477dae39e89`: FIFO (`:585`), timeout (`:651`), launch failure (`:516`), malformed candidate (`:716`), option-shaped-parent (`:285`) | fail-closed; timeout is a failure, never invalid; no `open()` that waits forever | **planned** Rust NPP report tests + installed Tools-Python NPP lane | existing Python receipt at `982c2e22…`; Spec #292 |
| JATS/HTML context / golden / XSD evidence and no-artifact guards | Tools-owned **Rust XSD replacement** (required); Python harness supplemental during transition | Spec #249/#292 fixtures; pinned offline JATS 1.4 schema closure; missing-resource and remote-resolution negatives | golden vectors; no-artifact guard; wrapped-fragment ≠ full-article | Rust XSD check required; Python harness supplemental; explicit missing-resource/remote-resolution negatives | Spec #292 receipts |
| Combine/strip payload recovery and parent-link failures | `combine`, `strip`, `verify_parent_links` | Spec vectors; #231 strip; #229 parent | payload recovered; parent identity recomputed | Rust L1 + wrapper native | #229/#231 receipts |
| SeqCol shared vectors and pinned algorithm | `seqcol_reader`, `seqcol_bytes` | Spec SeqCol vectors; refget/gtars pins | pinned algorithm; FHR framing applied on the payload | Rust L1 parity | #268 receipt |
| Accepted Janeway article-data cases | `microdata_export`, `microdata_embed` | #208 accepted Janeway requirements; plugin fixtures | semantic round trip; type/array/identifier/role/unit; missing/ambiguous scope; incomplete header; unsupported forms; size/depth/unsafe markup; metadata-only no invented checksum; revision invalidation; badge excludes form-generated; no-data distinct from failed attached-file verification | plugin native route tests | #23/#244 receipts cover only the cases they exercised; remaining approved-table and badge/no-data checks **planned** |

Historical fixture bytes and MP-4's freeze are preserved; isolated new candidate
outputs and approved/public or synthetic fixtures are used. Missing or skipped
checks are not passes. The final 100%-Rust migration needs parity and
bridge-retirement receipts; external pilot human gates are not added to Phase 1.

### 8.6 Consumer support profiles

Tools data files selected by profile id (#207 §7). Each wrapper's native tests
assert that the installed engine reports exactly its profile, so no profile can
widen silently.

| Profile | Contracts and releases | Draft lanes | Formats through the engine | Numbers |
| --- | --- | --- | --- | --- |
| Python (toolkit 0.13.1 baseline) | v0.3.0–v0.8.0 incl. FHT 1.0 (`bioheaders/schemas/bundled.json`); native FHGM model contract 0.1 separately gated | FHT/FHGM opt-in | 4 sequence formats; JSON-LD/microdata stay in retained Python code (#206) | exact integers; decimals as float |
| R | v0.3.0–v0.6.0 (`inst/schemas/versions.json`, `inst/VENDORED.json`) | FHT/FHGM pins (`inst/VENDORED.json`) | 4; JSON-LD/microdata `NOT_RUN` | `consumer_exact_integer_bits = 53` |
| Julia | v0.3.0–v0.6.0 (`schemas/registry.json`, `schemas/provenance.json`) | yes (`drafts/provenance.json`) | 4; JSON-LD/microdata undecided | exact (`BigInt`) |
| Perl (decision 13, initial) | released v0.3.0–v0.6.0 contracts | none at first; draft support needs a later decision | 4; JSON-LD/microdata `NOT_RUN` | exact (`IV`/`UV`/`Math::BigInt`) |
| JS | independent; not an engine consumer | — | — | supplemental differential only |

Python's published FHT and native FHGM do **not** promote the R, Julia or Perl
profiles. Each widening needs its own issue, regression evidence and review.

## 9. NOT_RUN, receipts and guards

Named `NOT_RUN` reasons: `outside-engine-scope:<format>`,
`outside-profile:<release|lane>`, `spec-undecided:<topic>`, `not-requested`,
`blocked-by:<layer>`. A missing runtime, missing corpus, crash or timeout is a
failure, never a `NOT_RUN`. Errors and timeouts never count as invalid.

Each receipt records: corpus label, manifest sha256 and Spec commit; engine
version, ABI version, bundle id and profile id; package version and platform
triple; vectors total/run/passed/failed and `NOT_RUN` by reason per format;
native runner totals (tests/failed/errored/skipped); CI run id.

Each primary job fails when: the digest is not the pinned one; the count differs;
zero tests or vectors ran; any undeclared skip; a declared `NOT_RUN` ran or an
undeclared vector ran; the accounted vectors differ from the manifest; the test
count is below the floor; the receipt is missing or unparsable; any failure.

**Review and merge.** The operative rule is the current conditional cross-family
policy: an agent may merge only with independent cross-family approval of the
exact head, current-head green required CI, all review findings dispositioned,
and an exact-head/protection recheck immediately before merge. A human maintainer
may explicitly override or merge directly; a source merge is not adoption,
publication or deployment. Missing, failed or `NOT_RUN` checks are never passes.

**G1 accounting remains visible.** Decision 21 requires, before any R, Julia or
Perl implementation: the frozen-suite receipt, pinned current-suite evidence
(C-SOURCE at its recorded digest), and installed Python acceptance. The settled
frozen-suite accounting is **228 accounted = 198 passed + 30 R4-superseded,
0 failed**, plus **63 declared `NOT_RUN`**; the 30 superseded cases are recorded
separately and never relabelled as passes. G1 remains open; this design does not
change that pass criterion.

## 10. Native-language acceptance, pins and supplemental differentials

- Rust/Cargo owns primary core tests. Python, R, Julia and Perl each own their
  wrapper's primary tests, conformance runner, fixture/bundle provenance,
  assertion/count/receipt logic and acceptance guards in that wrapper's native
  language.
- Primary acceptance runs through the real installed binding and its native
  values/errors. No foreign-language helper, reference CLI or Rust-only suite
  decides or substitutes for wrapper acceptance; missing/zero/skipped controls
  are also native.
- Permitted: Rust engine calls, native compilers/Cargo, package-build tools, CI
  workflow YAML, shell setup and artifact transport.
- Cross-language/reference differentials run in separately named
  `supplemental-*` jobs, non-required, never the source of an expectation and
  never a prerequisite for native acceptance.

**Foreign-helper inventory and migration (decision 16).** The Python
`declared-references` controls in R and Julia become supplemental **in the same
PRs that add equivalent native required checks** (R#28/R#29, Julia#20/#21); the
reference and pin checks stay required for the whole transition. The R
`differential-supplemental` hashlib job and the Julia `differential` job stay
supplemental through the transition and are retired at #215. The independent JS
reference job is a recommendation for the JS maintainers, outside Project 14.
Do not bypass the native guards that forbid a `Cargo.toml` or mandate a schema
library; amend them deliberately in the wrapper issues.

**Core pin (decision 15).** Core L1 reader-policy tests use `34bbe21a`; the
written diff is research.md R10. Consumers keep their current pins until their
own acceptance and repin.

**Documentation and registry candidates** (Python#3/#4, R#30/#31, Julia#22/#23,
Perl#3/#4) reuse the same native runners on the **candidate** artifact and, for
the release check, on the **exact installed release artifact**; they also carry
installed provenance, count, receipt and missing-test guards: Python
doctest/pytest; R `R CMD check` examples and vignettes; Julia Documenter
doctests; Perl `Test::Pod` plus example tests. A passed package build or
candidate run is not registry publication evidence.

## 11. Perl acceptance profile

- Perl tests use `Test::More`/`Test2::V0` with `prove` or equivalent, against the
  installed Perl distribution and the actual binding, with pinned
  Specification-owned expectations.
- Perl-native conformance/provenance verification, assertion/count/receipt
  accounting and missing/zero/skipped guards are required; cross-language
  differentials are supplemental and not prerequisites.
- Initial profile (decision 13): the four sequence formats and the released
  v0.3.0–v0.6.0 contracts; JSON-LD and microdata `NOT_RUN`; no draft lanes.
  Draft support needs a later decision.
- Perl-specific cases: byte/UTF8/NUL/length handling, memory ownership and
  exactly-once release, error/panic mapping, and exact-number boundaries. No Perl
  FH semantic implementation is introduced; FH parsing, schema, validation and
  checksums stay in the Rust core.

## 12. Residuals and owners

| Residual | Owner | Why it does not block design closure |
| --- | --- | --- |
| R13 `>309`-digit clarification + vector | Specification owner (Adam) | Design specifies behavior and the `NOT_RUN(spec-undecided)` case; criterion 7 requires named NOT_RUN, not the artifact |
| L1/L2/L3 runtime evidence | Tools + each wrapper | Design issue; implementation remains with owners |
| Foreign-helper migration | R/Julia owners, same PRs | Decision 16 fixes the boundary and timing |
| Consumer pin repins | Each wrapper | Core pin settled; consumer pins are implementation |
| Platform matrix | #210 | Design references L3; platform ownership is separate |
| Registry publication/deployment | Maintainers | Separate authority; a source merge is not publication |
