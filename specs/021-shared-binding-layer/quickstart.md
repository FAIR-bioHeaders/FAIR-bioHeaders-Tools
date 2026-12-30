# Quickstart: validating specs/021

How a reviewer proves each move PR and the phase as a whole. Commands follow the CI workflows
(`.github/workflows/rust.yml`, `wasm.yml`, `engine-python.yml`); run them from a clean checkout of
the PR head with the pinned corpora (`FH_SPEC_V060`, `FH_SPEC_34BBE21A`, `FH_SPEC_V100`) checked out
as CI does. Keep `CARGO_TARGET_DIR` off `/tmp` (a small RAM disk). One local build at a time.

## 1. Engine and C ABI

```bash
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo +1.85 build --workspace --locked          # MSRV (FR-053)
cargo deny check                                 # FR-031 once same-file lands
```

Expected: all pass; `tests/file_safety.rs` runs every applicable case without the `race` tag and
the in-crate race module (`src/migrate/file_tests.rs`) every applicable `race` case, each
asserting that it ran its whole half.

## 2. Wasm module, oracle build and parity cases

```bash
cd crates/fair-bioheaders-tools-wasm
cargo build --target wasm32-wasip1 --release --locked
cargo build --target wasm32-wasip1 --release --locked --features room-oracle   # R-01
FH_WASM_CASES=$PWD/target/wasm-parity/cases.jsonl cargo test --locked
```

The release module must export no `fh_test_*` function (the CI "no fault-injection export" step
gains `fh_test_room_*`). In PR-02 only (by hand, research R-01): the release module built with
`RUSTC_BOOTSTRAP=1 RUSTFLAGS=-Zlocation-detail=none` is byte-identical to the same build of the
base, built from the same path; without the flag only panic line numbers in the data section
differ.

## 3. Node and Java replay, sweeps and the oracle

```bash
cd crates/fair-bioheaders-tools-wasm/js
FH_WASM_MODULE=... FH_WASM_ORACLE_MODULE=... FH_WASM_ORACLE_SEEN=<seen-dir> FH_WASM_CASES=... \
  FH_WASM_REQUIRE=1 node --test test/*.test.js test/*.test.mjs
cd ../java && mvn -B -ntp verify -Dfhcore.oracleModule=... -Dfhcore.oracleSeen=<seen-dir>
```

Expected: parity identical for every case (SC-004); every sweep step a result or `FH_E_RANGE`
(SC-001); oracle violations exactly the baseline's entries, none new, none past its `max_excess`, no trap
under the probe, and none stale across the Node and Java runs (`node ci/room-oracle-check.mjs
<seen-dir> --require node,java`, SC-002); the
file-safety runner passes every applicable case (SC-007).

## 4. Byte identity across a move PR (R-12)

Generate the parity cases at the PR's base and at its head and compare:

```bash
git worktree add ../base <base-sha>
(cd ../base/crates/fair-bioheaders-tools-wasm && FH_WASM_CASES=/var/tmp/base.jsonl cargo test --locked --test parity_cases)
(cd crates/fair-bioheaders-tools-wasm && FH_WASM_CASES=/var/tmp/head.jsonl cargo test --locked --test parity_cases)
diff /var/tmp/base.jsonl /var/tmp/head.jsonl
```

Expected: no difference, or only the lines the PR's description lists as intended fixes or as
new cases (PR-07 adds the cross-binding options cases to the parity output). The PR's
receipt records the two SHA-256 digests.

## 5. PyO3 and the Python wrapper

```bash
cd crates/fair-bioheaders-tools-python
maturin develop --release
python -m pytest -q tests
```

Expected: `tests/test_file_safety.py` passes every `replace-or-in-place` case for the platform;
the `_descriptor_number` table (SC-009) passes.

## 6. Performance (SC-008)

```bash
cargo test --release --locked -p fair-bioheaders-tools --test long_options -- --nocapture
```

Expected: 45,000 distinct keys read in under 0.2 s on the CI Linux runner; 90,000 keys at most
2.5 times as long. The tests assert 0.2 s and 0.5 s and print the ratio: a busy machine alone can
push it past 2.5, so read it on a quiet one.

## 7. Windows (CI only)

The `test-windows` job in `rust.yml` (engine) and `file-safety-windows` in `wasm.yml` (hosts).
Expected: green and, after the D1 PR, gating (SC-010).

## 8. Phase close

- `crates/fair-bioheaders-tools-wasm/tests/data/room-oracle-baseline.json` is
  `{"version":1,"entries":[],"spent_block":[]}`.
- No binding source contains a room constant or a room estimator (`grep -n "TREE_NODE\|json_room\|_tree(\|lines_room\|_ROOM\b\|_FIXED\b\|JSON_PER_\|options_room\|reserve_strip_call" crates/fair-bioheaders-tools-wasm/src/api.rs` finds
  nothing; exact `try_reserve_exact` sizes of a buffer about to be filled are not estimates, SC-005).
- No binding crate parses options, builds a document tree or matches engine errors to codes itself
  (`grep -rn "serde_json::from_slice\|camel_document\|fn migrate_failure\|json_to_py" crates/fair-bioheaders-tools-capi/src crates/fair-bioheaders-tools-python/src crates/fair-bioheaders-tools-wasm/src`
  finds only the C and Wasm `migrate_failure`, which hand on the code, message and document of
  `binding::failure`; error-code matches such as PyO3's `migrate_err`
  on `MigrateError::Usage` move into `binding::failure` and are checked in each move's review;
  SC-006).
- `crates/CHANGELOG.md` lists F1, F3, F11, F13, F14 and D5 as behaviour fixes.
