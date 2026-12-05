# Vendored crates

## bytecount 0.6.9

`bytecount/` is the published [bytecount](https://crates.io/crates/bytecount)
0.6.9 (Apache-2.0 OR MIT, by Andre Bogus and Joshua Landau; `LICENSE.Apache2`
and `LICENSE.MIT` are its licence files, unchanged). It is used through
`[patch.crates-io]` in `../Cargo.toml`.

**Changes** (Apache-2.0 section 4(b)), made by the FAIR-bioHeaders
contributors in 2026, all to stop SIMD128 instructions reaching wasm32
builds that do not enable the `simd128` target feature:

- `src/lib.rs`: the three `cfg(target_arch = "wasm32")` conditions that
  select the wasm32 SIMD path (the module gate and the `count` and
  `num_chars` dispatch) now read
  `cfg(all(target_arch = "wasm32", target_feature = "simd128"))`, plus a
  change notice at the top of the file;
- `src/simd/mod.rs`: the same condition on the `wasm` module, plus a change
  notice;
- `Cargo.toml`: a `[lints.rust] deprecated = "allow"` table (with a comment),
  so the vendored copy builds warning-free under this workspace's lints.

Nothing else differs from the published crate. The same change is drafted
for upstream; this copy goes once a release carries it.
