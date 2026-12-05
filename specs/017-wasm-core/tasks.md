# Tasks: WebAssembly build of the core (first slice)

## Phase 0: Claim and research

- [x] T001 Claim W-Wasm on #214 (7432243768) and link it from #249.
- [x] T002 Prototype: build the engine for wasm32, list imports and features, and measure size and throughput natively, under Node and under Chicory (research R1–R7).
- [x] T003 Post the proposed export surface on #214 before finalising it (7432725112).

## Phase 1: PR 1, Tools

- [x] T004 Crate `fair-bioheaders-tools-wasm` as its own workspace (`exclude` in the root); `[patch.crates-io]` vendored bytecount with the simd128 gate; profile (opt "s", fat LTO, abort, strip); sha2 `force-soft-compact`.
- [x] T005 `src/api.rs`: options, info, verify, stream, header report, strip and `container_for_name`, as field-complete JSON projections with C ABI codes.
- [x] T006 `src/abi.rs`: memory, the handle table, results, exports and `fault-injection` `fh_test_panic`.
- [x] T007 `tests/parity_cases.rs`: native cases over C-FROZEN, C-SOURCE, C-FHT, C-POLICY, header-report, strip, SeqCol and vitalStats inputs, options and bad arguments (9,130 cases), with a receipt; `tests/lockfile.rs`.
- [x] T008 `js/`: host, types, `package.json`, the parity replay and API tests (handles, codes, trap).
- [x] T009 `java/`: Maven project with Chicory, `FhCore`/`FhEngine`/`FhStream`/`FhException`, the parity replay and API tests (trap included).
- [x] T010 `.github/workflows/wasm.yml`: lints, native cases, module and fault builds, feature validation, import allowlist, size; Node 20, 22 and 24; Chicory on Java 17 and 21; cargo-deny; receipts.
- [x] T011 README, CHANGELOG, the release runbook note; the bytecount upstream patch and issue/PR text drafted locally (not posted; follow-up).
- [ ] T012 Open the PR with the receipt block, size and throughput; get CI green; report.

## Later (not in this PR)

- [ ] T013 Slice 2 exports: chunked strip, SeqCol, vitalStats, combine/convert, parent links on bytes, FHGM.
- [ ] T014 Release: build and attest the module in `release.yml`, generate notices for the Wasm workspace, and publish to npm and Maven once the names are decided.
- [ ] T015 Tools-Java and Tools-JavaScript: route their rules through the packages.
- [ ] T016 Drop `vendor/bytecount` once upstream gates its wasm SIMD.
