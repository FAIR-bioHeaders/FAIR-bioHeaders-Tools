# Fuzz targets

cargo-fuzz targets for the Rust engine, run on nightly:

```sh
cd fuzz
cargo +nightly fuzz run seqcol -- -max_total_time=600
```

CI runs them on a schedule, or when dispatched by hand. See `supplemental-fuzz` in `.github/workflows/rust.yml`.

`Cargo.lock` here is the workspace lockfile plus the fuzz-only crates. The targets therefore build against the same flate2 and zlib-rs versions that the engine ships. When `../Cargo.lock` changes, refresh it: copy that file here and run `cargo +nightly metadata --format-version 1 > /dev/null`.

## Regression seeds

Local corpora (`corpus/<target>/`) are git-ignored. The exceptions are `corpus/<target>/regression-*` files, which are checked in: these are minimised inputs from fixed bugs (Tools#214). `cargo fuzz cmin` rewrites a corpus directory and deletes those seeds. If you minimise a corpus, restore them afterwards with `git checkout -- corpus`.

Some targets read selector bytes before the input:

- `seqcol` uses its first byte as the chunk size.
- `gzip` and `verify` use their first two bytes as the chunk size; the data starts at byte 3.
- `verify_paths` uses its first byte as the container (byte % 7) and the mode (byte / 7 % 3: Verify, Validate, whole-input Validate), and the next three bytes as the seed of its split points and short-read lengths; the data starts at byte 5. Its property (every entry point gives the same report) is in `crates/fair-bioheaders-tools/tests/differential/mod.rs`, shared with the engine's `tests/entry_points.rs`. It writes each input to a scratch file in the temporary directory (`TMPDIR`) for the path entry points. Its regression seeds are the `verify` ones, one per mode.

A seed for these targets starts with those bytes.
