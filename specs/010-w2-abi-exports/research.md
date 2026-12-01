# Research: W2 slice D

## R1. Result shape for combine and convert

**Decision**: one handle, `fh_written`, for both; status OK/REJECTED; output bytes only in memory; text fields header type and checksum (combine); bytes produced; diagnostics = the warnings, or the one rejection.
**Rationale**: `Combined`, `CombineSummary` and `Converted` share every field but the checksum; one projection keeps C and Python symmetric and mirrors `fh_strip` (verdict = `FH_OK` + status + diagnostic).
**Alternatives**: separate `fh_combine`/`fh_convert` handles (twice the symbols, same accessors); returning `fh_result` (the read result has no output or checksum-stamped fields).

## R2. vitalStats result

**Decision**: `fh_stats` with three statuses: computed, rejected (framing diagnostic) and no-stats (the reference's data message, which has no registry code). Twelve `uint64` statistics by index; contig N50..L90 and GC absent (`FH_E_RANGE`) when the Rust API has `None`. GC is exported as hundredths (exact integer); Python's `values` builds the reference dict with `gcContent = hundredths / 100` (the correctly rounded float of the decimal, as the reference's `round`).
**Alternatives**: a JSON view (the ABI keeps JSON derived-only); a `double` GC (loses the exact rounding the engine computes).

## R3. Combine path form

**Decision**: metadata from a path too (`Engine::read_metadata_path`, streaming `verify_path`); the metadata path is passed to `combine_path`'s `inputs`, so it is refused as the output by any link. Parity: the file form's projection equals the in-memory form's for all 1057 manifest entries (rejections included), so reading by path does not change outcomes.
**Python extras**: `combine_stream` (a writable file object, used for standard output by the toolkit) over the new `Engine::combine_path_writer`, and `combine_path(output=None)` returning the output in memory.

## R4. Folding the pass-2 re-hash

**Measured** (860 MB FASTA, release build, warm cache): read 0.52 s, SHA-512/256 alone 1.92 s, SHA-256 0.66 s (SHA-NI), CRC32 0.12 s, SipHash-1-3 0.09 s, strip 0.18 s, `combine_path` 4.8 s.
**Decision**: pass 1 runs the checksum stream plus a keyed SipHash-1-3 digest (std `RandomState`, random key per call) and length of every stripped byte; pass 2 computes only that digest and length while writing and fails when either differs. After: 3.2 s.
**Rationale**: the check exists to catch the input changing between reads (a stamped checksum must match the bytes written). A keyed 64-bit PRF detects any accidental change with probability 1 − 2⁻⁶⁴ and gives a concurrent writer no way to aim for a collision without the key; a CRC would. SHA-256 would be faster than SHA-512/256 only on hosts with SHA extensions. Pass 2 no longer re-frames what it writes; the strip stage of pass 2 still frames the input, and the content check covers the rest.

## R5. Containers

**Decision**: explicit containers everywhere in the writers (`FH_C_AUTO`/`'auto'` refused) and combine's sequence container checked before anything is read, in C and in PyO3 alike. The Rust API's `convert_bytes(from = Auto)` would sniff; the bindings do not, as the reference takes the form from the command.

## R6. Parity across three languages

**Decision**: a canonical text projection of each manifest entry's result (every field, diagnostics with all nine fields) built identically in `writers_abi.rs` and `test_writers.py`; the Rust API's projection SHA-256 is committed (`w2-abi-projection.json`, regenerated with `FH_REGENERATE_PROJECTION=1`). C must equal Rust live; Python must equal the committed digests; every alternative form (file, stream, memory) must equal the in-memory projection.
