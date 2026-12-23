# Fuzz targets

cargo-fuzz targets for the Rust engine, run on nightly:

```sh
cd fuzz
cargo +nightly fuzz run seqcol -- -max_total_time=600
```

CI runs them on a schedule, or when dispatched by hand. See `supplemental-fuzz` in `.github/workflows/rust.yml`.

`Cargo.lock` here is the workspace lockfile plus the fuzz-only crates. The targets therefore build against the same flate2 and zlib-rs versions that the engine ships. When `../Cargo.lock` changes, refresh it: copy that file here and run `cargo +nightly metadata --format-version 1 > /dev/null`.

## Regression seeds

Local corpora (`corpus/<target>/`) are git-ignored. The exceptions are `corpus/<target>/regression-*` files, which are checked in: these are minimised inputs from fixed bugs (Tools#214); and `corpus/<target>/seed-*` files, hand-made seeds (see `verify_paths` below). `cargo fuzz cmin` rewrites a corpus directory and deletes those seeds. If you minimise a corpus, restore them afterwards with `git checkout -- corpus`.

Some targets read selector bytes before the input (offsets are 0-based):

- `seqcol` uses byte 0 as the chunk size; the data starts at offset 1.
- `gzip` and `verify` use bytes 0-1 as the chunk size; the data starts at offset 2.
- `verify_paths` uses byte 0 as the container (byte % 7) and the mode (byte / 7 % 3: Verify, Validate, whole-input Validate); bytes 1-3, with byte 0, as the 32-bit seed of its split points and read lengths; and bytes 4-5 (`rep`, `split`) to amplify the data, which starts at offset 6: when `rep >= 0xe0`, `data[..at]` then `data[at..]` repeated `1 << ((rep & 0x1f) % 21)` times, with `at = split * len / 256`, capped near 1.25 MiB (a smaller `rep` leaves it as it is). The scheduled job runs it with `-max_len=2097152 -timeout=60`. Its property (every entry point gives the same report) is in `crates/fair-bioheaders-tools/tests/differential/mod.rs`, shared with the engine's `tests/entry_points.rs`. Each run writes its input to a scratch file in the temporary directory, so point `TMPDIR` at a disk rather than a small RAM disk.

- `migrate` uses byte 0 bit 0 as the mode. In the arbitrary mode (0), byte 0 / 2 is the container (% 7) and byte 1 splits the rest: the first `byte1 * len / 256` bytes are an RFC 6902 patch, the remainder the input. In the built mode (1), a valid source file is made, so that `migrated` is reached: byte 0 / 2 picks FHR 2.1 FASTA, FHR 2.1 GFA or FHGFF3 1.2 GFF3 (% 3), byte 1 is the length of a `documentation` value taken from the rest, and what follows becomes the payload; the file is stamped by `combine_value`. In both modes byte 2 bit 0 is `check_only`, bit 1 gzips the built input, bit 2 migrates under an engine whose `header_bytes` is 2048 (the held-lines paths: the early decision, a late header line, the limit), bit 3 adds a comment line to the built header (and, for GFF3, bit 0 of byte 3 adds a header line after the directives), and bits 4-7 with the input length seed the stream's split points and output budget. The data starts at offset 3. Every input also runs through `migrate_stream`, which must agree with `migrate_bytes`; any internal error fails.

A seed for these targets starts with those bytes.

`corpus/migrate/` has checked-in `seed-*` files for both modes: built FASTA (with markers, a comment line, gzip, `check_only`), GFA and GFF3 (with directives), and a C-V100 FHR 2.1 FASTA vector in the arbitrary mode, with and without a patch.

`corpus/verify_paths/` also has checked-in `seed-*` files: valid inputs with correct checksums for every container and mode (gzipped too for FASTA, GFA and GFF3), which mutation cannot produce; and `seed-amplified-fasta-*`, a FASTA amplified past 64 KiB. Repeating part of an input changes the covered bytes, so an amplified input is never Valid under Verify (`seed-amplified-fasta-verify` is Invalid, a checksum mismatch; it is Valid under Validate and whole-input Validate). Large Valid Verify inputs are covered by the engine's `large_inputs_agree` test. Its `regression-*` files are the `verify` ones in its layout, one per mode.
