# Shared conformance, precision and per-wrapper acceptance design

Maintained design for [Tools #208](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208).
This document consolidates the Phase-0 design record
([#208 comment 7172955174](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7172955174))
and the maintainer decisions
([7173760488](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7173760488),
[7284799434](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/208#issuecomment-7284799434))
into the repository so the acceptance criteria have a durable home.

**Status: design.** Nothing here implements, releases, adopts or deploys. Contracts and
corpora stay owned by FAIR-bioHeaders-Specification; the Rust core stays in this
repository; each wrapper stays in its own repository. A passed build is not
publication evidence, and a wrapper agreeing with the core is not independent
correctness.

## 1. Scope and authority

| Surface | Owner | Role in this design |
| --- | --- | --- |
| Contracts, corpora, conformance manifests | FAIR-bioHeaders-Specification | Sole source of expectations; never regenerated from implementation output |
| Rust core (`crates/`, `specs/006+`) | FAIR-bioHeaders-Tools | L1 spec→core acceptance; Rust/Cargo primary tests |
| Python wrapper/application | FAIR-bioHeaders-Tools-Python | L2/L3 native Python acceptance; PyPI candidate checks |
| R wrapper | FAIR-bioHeaders-Tools-R | L2/L3 native R acceptance; CRAN candidate checks |
| Julia wrapper | FAIR-bioHeaders-Tools-Julia | L2/L3 native Julia acceptance; General candidate checks |
| Perl wrapper | FAIR-bioHeaders-Tools-Perl | L2/L3 native Perl acceptance; CPAN candidate checks |
| JavaScript | FAIR-bioHeaders-Tools-JavaScript | Independent implementation; supplemental differential only, never an engine consumer |

## 2. Criterion-to-evidence matrix

Every #208 acceptance criterion is mapped to a maintained document, an
authoritative fixture or receipt, an owning repository and a required check.
"Maintained document" means a repository file or a dated issue/PR record that is
the durable home for that requirement; it is not a chat summary.

| # | #208 criterion | Maintained document | Authoritative fixture / receipt | Owning repo | Required check |
| --- | --- | --- | --- | --- | --- |
| 1 | Immutable corpus identity by tag/commit/digest | This doc §3; #208 design §1 | C-FROZEN `v0.6.0` manifest sha256 `cdbb79b1…`; C-SOURCE `34bbe21a` manifest sha256 `7c10fb83…` | Specification | Every runner verifies manifest digest and count before running; receipt records both |
| 2 | Independent spec→core, core→binding, installed-package layers | This doc §4; #207 design §2 | Spec manifests; frozen language-neutral binding-contract vector file; installed-package receipts | Tools + each wrapper | L1 `cargo test`; L2 native wrapper suites; L3 clean-environment installed runs |
| 3 | Inventory goldens, retired predicates, parser differentials, compressed negatives | This doc §5; #208 design §7 | Frozen fixture bytes; retirement crosswalk `c648601b…`; R1 gzip/BGZF negatives | Specification + Tools + wrappers | Digest/count gate; supplemental differential jobs; no frozen byte rewritten |
| 4 | Preserve SHA-512/256, YAML R8/R11/R12/R13, V1–V7, format, date/URI/regex, integral numbers, family predicates | This doc §6; #207 design §4/§5 | Spec conformance vectors; `fasta-nan-vital-stats`, `fasta-infinity-vital-stats`; R8/R11/R12/R13 vectors; V1–V7 selection vectors | Specification + Tools | L1 core vectors decided against Spec expectations; L2 binding-contract vectors |
| 5 | R `2^53-1` precision boundary; Python/Julia exactness | This doc §7; #207 design §4 | R profile `consumer_exact_integer_bits = 53`; R #45 native Windows 12/12 receipt; Julia #34 installed 13-case/91-assertion receipt | Tools-R, Tools-Julia | Native precision tests and installed acceptance in each wrapper |
| 6 | FHT/native FHGM, older releases, model-vs-header, unsupported serializations | This doc §8; #208 design §4 | Bundled schema registry; FHT `v0.7.0` lane manifest `23868270…`; FHGM model contracts | Tools + Tools-Python | Profile-selection tests; conformance lanes; no automatic wrapper repin |
| 7 | Named NOT_RUN, per-format counts, receipts, missing/zero/skipped guards, review/merge gates | This doc §9; #208 design §6 | Receipt field list; named NOT_RUN reasons | Tools + wrappers | Native guards fail on zero tests/vectors, undeclared skips, count mismatch, missing receipt |
| 8 | Native-language CI rule as an acceptance gate | This doc §10; Specification #296 native-language rule | Wrapper CI workflows | Each wrapper | Primary native jobs required; foreign helpers supplemental only |
| 9 | Primary acceptance through each installed binding and native values/errors | This doc §4/§10; #208 design §3/§5 | Installed-package receipts; byte/ownership/error/panic cases | Each wrapper | Clean-environment installed run; no source tree on the load path |
| 10 | Permit Rust calls, native build, transport; differentials supplemental; migrate foreign helpers | This doc §10; #208 design §3/§7 | Foreign-helper inventory | Tools + wrappers | `supplemental-*` jobs non-required; no foreign helper decides primary acceptance |
| 11 | Perl as a native wrapper acceptance target | This doc §10/§11; Perl#1 design | Perl#1 mapping; pinned specification-owned expectations | Tools-Perl | `prove`/Test2 against the installed distribution and actual binding |
| 12 | Perl-native conformance, provenance, counts, receipts, guards | This doc §11; #208 design §6 | Perl receipt and TAP aggregator | Tools-Perl | Perl-native guards; no foreign driver or Rust-only suite decides |
| 13 | Perl byte/UTF8/NUL/length, ownership/release, error/panic, exact-number cases | This doc §11; #207 design §3/§5 | Perl#1 byte/ownership/error mapping | Tools-Perl | Perl-native tests; no Perl FH semantic implementation |
| 14 | Native acceptance for docs/examples and PyPI/CRAN/General candidates | This doc §10; Python#3/#4, R#30/#31, Julia#22/#23 | Installed-package documentation checks | Each wrapper | Native doctest / `R CMD check` examples / Documenter / `Test::Pod`; package build ≠ publication |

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

## 4. Three acceptance layers (kept separate)

| Layer | Question | Oracle | Owner / language |
| --- | --- | --- | --- |
| **L1 spec→core** | Does the Rust core implement the Specification? | Spec manifests and policy cases at pinned digests, plus Tools-owned targeted vectors whose expectations cite a Spec line | Tools, Rust/Cargo |
| **L2 core→binding** | Does each binding project the core faithfully with native values, errors and ownership? | (a) the same Spec corpora decided against Spec expectations; (b) a frozen language-neutral binding-contract vector file; (c) byte/ownership/error/panic cases | Each wrapper, native language |
| **L3 installed package/platform** | Does the installed artifact work on each promised platform? | L2 suites run from the installed package in a clean environment; installed engine/ABI/bundle/profile identity asserted | Each wrapper's package issue; platforms owned by #210 |

Wrappers agreeing with each other through one engine is L2 evidence, never L1.
The independent JavaScript implementation runs a supplemental core-vs-JS
differential. Cross-compiling, building or importing a package is not L3.

## 5. Goldens, retired predicates and differentials

- Frozen fixture bytes and expectation baselines are never rewritten to make a
  new engine pass. Retired predicates and canonical counterparts are accounted
  in the retirement crosswalk, not deleted.
- Parser differentials and compressed-input negative controls (gzip/BGZF R1
  negatives, CRC behavior, record-aware provenance) stay in the inventory.
- Foreign-language acceptance helpers to migrate are listed in §10. They are
  moved into the owning wrapper's native language, or relabelled
  `supplemental-*` and made non-required.

## 6. Semantics the core must preserve

- Exact SHA-512/256 coverage over the (decompressed) file bytes except the
  root-level checksum line; base64(SHA-512/256), not truncated SHA-512 or SHA-256.
- YAML R8/R11/R12/R13 scalar rules, including exact integers and the finite-number
  rule; V1–V7 version selection; JSON Schema `format` assertions; date, URI and
  regex behavior; integral numbers; family predicates that sit outside JSON Schema.
- Compressed input: gzip and BGZF are read as decompressed bytes; a truncated
  trailer or late metadata line is rejected, not silently accepted.

## 7. Precision and the R13 normative artifact

- R keeps `consumer_exact_integer_bits = 53` as a structured `Limit` /
  `LIMIT.consumer-integer` outcome; the core still computes exactly.
- Python and Julia preserve exact integers; deliberate representation changes
  need their own disposition and regression evidence.
- **Decision 10 settled the R13 semantics**: integer literals stay exact;
  binary64 overflow rules apply on the floating-point path; a documented
  resource limit may still apply to integer size.
- **Missing normative artifact.** The authoritative Specification clarification
  and the `>309`-digit vector are not present in the repository: the current
  `conformance/manifest.json` contains only the NaN/infinity vectors
  (`fasta-nan-vital-stats`, `fasta-infinity-vital-stats`), and `docs/FORMAT.md`
  still carries general finite/overflow wording rather than the exact-integer /
  binary64 clarification. The case therefore remains
  `NOT_RUN(spec-undecided)`, and no engine or wrapper may count it as a pass.
- **Owner and supply.** The Specification owner (Adam, with the #208 R13 handoff)
  must supply the separately reviewed normative clarification and the
  `>309`-digit vector, or record an explicit alternative authority. Until it
  lands, the design specifies the behavior and the named NOT_RUN; it does not
  claim the case is decided by the current prose.
- **Does this block design closure?** No. #208 criterion 4 requires the design
  to preserve R13, and criterion 7 requires named `NOT_RUN` outcomes with
  receipts and guards. The design records the behavior, the missing artifact,
  the `NOT_RUN(spec-undecided)` case and its owner. The runtime/wrapper case
  stays `NOT_RUN` until the artifact lands; that is a residual routed to the
  Specification owner, not a missing design row.

## 8. Downstream behavior the cutover must preserve

These are concrete acceptance examples, not new scope. Each maps to existing
open ownership.

### 8.1 NPP revision-bound export and JATS

- The article table and its download are generated together; the download is
  parsed from the approved table's microdata, never scraped from visible cell
  text or substituted with an unrelated stored original
  (plugin #17, plugin #23).
- Export is bound to the exact approved table/source/context/profile revision;
  changing any of them invalidates the verification, approval, table/download
  and badge evidence, and stale/cached downloads are refused
  (plugin #22 attachment boundary; plugin #23).
- Metadata-only export invents no checksum; a file-bound header requires the
  actual sequence bytes and computes the real SHA-512/256 over them; the two are
  never conflated (Tools #244 receipt: 136 passed, 14 export tests, no-fallback
  control).
- Actual Janeway rendering/JATS-to-HTML attribute preservation is a separate
  acceptance gate from source-fragment success; JATS byte-parity across journal
  and preprint surfaces is an executed invariant, and the corrected `0.1.1`
  mapping profile stays `adoption-pending` / `official:false` until David's
  dated acceptance (Spec #292, #249).
- Design requirement: L2/L3 acceptance for this lane must include
  revision-binding, invalidation, no-invented-checksum, no-silent-fallback and
  rendered-attribute checks, with the host-access prerequisite named when a real
  Janeway instance is unavailable.

### 8.2 microPublication byte integrity and parent identity

- MP-4 stays frozen: no extraction, hashing, rebuilding, repinning or
  parameterization of the kit; digest parent matching proves exact candidate
  identity, not derivation (Spec #293).
- Parent identity is answered by recomputing each supplied parent's SHA-512/256
  through the full family pipeline and comparing exact strings; a tolerated gap
  is a type-distinct `NotChecked`/`NotRun` state, never a pass, and `require_all`
  promotes it to fail (Tools #214 / #229; P2/P3 corrections in #241/#243:
  only digest-bearing parents compared, `ComparedNoMatch`, unchecked accessor).
- Design requirement: L1/L2 vectors must cover byte-exact integrity, gzip/BGZF
  transport, parent identity by recomputed digest, and the distinct
  pass/fail/not-checked/not-run outcomes, with no frozen MP-4 byte touched.

### 8.3 Galaxy Pearson input preservation and integrity reports

- The native `pearson_fasta` author round trip is one command with fail-closed
  gates: no silent conversion, tamper report versus job, strip recovers the
  original, and a machine-readable receipt (Tools #284, 9 gates pass at
  `974b834`).
- Native Pearson conversion can strip headers before tool execution, so tests
  must exercise the actual job-input bytes; a completed job can still contain a
  `FAILED` integrity report, which is a result, not a pass.
- Design requirement: L2/L3 acceptance for Galaxy lanes must test real
  job-input bytes, preserve the header through conversion, and treat integrity
  report outcomes as explicit pass/fail/not-run states.

### 8.4 Reusable qualification receipts

- R #45: native Windows/Rtools qualification for the packaged Rust lane, 12/12
  native cases and 18/18 CI, with the exact archive and compiler identities.
- Julia #34: installed-package acceptance, 13/13 cases and 91/91 assertions,
  archive sha256 `bd6ecf97…`, payload-tamper and not-checked controls.
- Gloria's installed pair: published engine `fair-bioheaders-tools` 0.5.0 /
  ABI 0.5 with the compatible toolkit `598d3a9` (`5bfe551` acceptable), reused
  by the Nextflow #51/#52 command/output/exit contract, gff3-validator #48
  malformed-`derivedFrom` behavior and the Janeway import/export path.
- Design requirement: L3 acceptance reuses these receipts where they answer the
  question and fills only the missing installed checks; it does not rerun a
  completed measurement to restart a lane.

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

Review and merge: independent review by another actual model, current-head CI,
recorded dispositions, human merge. Missing, failed or `NOT_RUN` checks are
never passes.

## 10. Native-language acceptance and supplemental differentials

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
- Documentation and registry candidates (Python#3/#4, R#30/#31, Julia#22/#23,
  Perl#3/#4) reuse the same native runners on the candidate artifact: Python
  doctest/pytest, R `R CMD check` examples and vignettes, Julia Documenter
  doctests, Perl `Test::Pod` plus example tests. A passed package build is not
  registry publication evidence.

## 11. Perl acceptance profile

- Perl tests use `Test::More`/`Test2::V0` with `prove` or equivalent, against the
  installed Perl distribution and the actual binding, with pinned
  Specification-owned expectations.
- Perl-native conformance/provenance verification, assertion/count/receipt
  accounting and missing/zero/skipped guards are required; cross-language
  differentials are supplemental and not prerequisites.
- Perl-specific cases: byte/UTF8/NUL/length handling, memory ownership and
  exactly-once release, error/panic mapping, and exact-number boundaries. No Perl
  FH semantic implementation is introduced; FH parsing, schema, validation and
  checksums stay in the Rust core.

## 12. Residuals and owners

| Residual | Owner | Why it does not block design closure |
| --- | --- | --- |
| R13 `>309`-digit clarification + vector | Specification owner (Adam) | Design specifies behavior and the `NOT_RUN(spec-undecided)` case; criterion 7 requires named NOT_RUN, not the artifact |
| L1/L2/L3 runtime evidence | Tools + each wrapper | Design issue; implementation remains with owners |
| Foreign-helper migration timing | R/Julia/JS owners | Design requires the boundary; timing is an implementation decision |
| C-POLICY pin reconciliation | Tools + wrappers | Design requires digest/count verification; pin choice is implementation |
| Platform matrix | #210 | Design references L3; platform ownership is separate |
| Registry publication/deployment | Maintainers | Separate authority; a source merge is not publication |
