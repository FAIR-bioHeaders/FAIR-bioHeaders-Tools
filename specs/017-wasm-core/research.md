# Research: WebAssembly build of the core

Measurements: a 253 MiB FASTA with an FHR header (`verify`, checksum over all
bytes), on one x86_64 workstation (Linux), rustc 1.100.0, Node 20.19.4,
Temurin 21.0.13, Chicory 1.7.5. Throughput is the second (warm) run.

## R1. Target: `wasm32-wasip1`, host-supplied imports

**Decision.** Build for `wasm32-wasip1`. Hosts implement its 15 preview1
imports themselves (about 60 lines each in JavaScript and Java): randomness
(hash seeds), the clock, `fd_write` to fds 1 and 2 (captured: a panic's
message) and `proc_exit` (a trap). Every file, directory and environment call
returns `EBADF`/`ENOTCAPABLE`/empty, and there are no preopened directories, so
the module cannot reach a file even through std. No WASI runtime is needed.

**Why not `wasm32-unknown-unknown`.** It was the first choice (no imports at
all). With the current dependency versions it can't be had:

- jsonschema 0.63.2 (and its `referencing`, `jsonschema-value`) depends on
  getrandom 0.3 with `wasm_js` on every wasm32 target, and ahash 0.8.15 (used
  by jsonschema) depends on getrandom 0.4 with `wasm_js` on wasm32.
- `wasm_js` makes the module import wasm-bindgen's glue
  (`__wbindgen_placeholder__`, `__wbindgen_externref_xform__`, 6 imports and
  ~80 extra exports), which only wasm-bindgen's generated JavaScript provides.
- getrandom's documented escape, `--cfg getrandom_backend="custom"`, does not
  compile in getrandom 0.4.3 while `wasm_js` is enabled (`Error::WEB_CRYPTO`
  is referenced but not defined; an upstream bug).
- On `wasm32-wasip1` getrandom uses WASI's `random_get` and wasm-bindgen is
  not a dependency at all.

**Rejected.** Running wasm-bindgen and supplying its hashed import names from
Java (fragile, tied to wasm-bindgen internals); downgrading ahash/getrandom
(against "follow current dependency versions"); `wasm32-wasip2`/components
(R2).

## R2. Interface: hand-written exports, JSON results

**Decision.** C-style exports over linear memory: the host copies inputs in
(`fh_alloc`/`fh_free`), calls an export, and reads a result handle's `rc`, JSON
and binary data. Engines, streams and results are `u32` handles in a table the
module owns; they are never reused, and an unknown, freed or wrong-kind handle
is `FH_E_INVALID_HANDLE` rather than undefined behaviour.

**Rationale.**
- Chicory runs core Wasm only: no component model, no wasm-bindgen glue.
- JSON is the one result format both JavaScript and every JVM language parse
  natively, and it keeps the export list short (an accessor per field, as in
  the C ABI, would be ~150 exports and as many host wrappers per language).
- The JSON field names follow the PyO3 dictionaries, so a result reads the
  same in Python and JavaScript.
- Numbers in metadata are written exactly (integers as digits, decimals as the
  canonical exact text). `JSON.parse` rounds past 2^53; the JavaScript host
  keeps the exact text (`result.json`) for a lossless parser, and Jackson can
  read `BigDecimal`. The number *lexeme* (`fh_value_number_lexeme`) is not
  exposed in this slice.

**Rejected.** The component model/WIT (Chicory has none; `jco` would serve
JavaScript only); wasm-bindgen (JavaScript only); per-field accessors.

## R3. Streaming

**Decision.** Export the engine's `Verifier` as `fh_stream_new/feed/finish`,
exactly as `fh_stream_*` in C. Hosts feed chunks of any size (the parity cases
use 1 and 61 bytes and whole inputs) and stop early for validate once a feed
returns `complete`, as `verify_reader` does. The generator asserts natively
that a chunked read equals the whole-input read for every case.

The header report takes whole inputs, as its engine API does. Strip takes a
whole input or, since slice 1b, a stream of chunks (R9). Slice 2a (0.3)
adds a chunked SeqCol: the strip pump of R9 feeding the engine's public
`SeqColDigester`, as `seqcol_reader` does in pull form, with no engine
change. A chunked vitalStats is not as cheap: `vital_stats_reader` feeds the
statistics in the reference's fixed windows from inside the pull loop, so a
push form needs an engine addition (T013e). Wasm memory is at most 4 GiB and never shrinks: hosts should stream
large files, and may discard an instance after a large whole-input call.

## R4. Dependencies: bytecount's SIMD and a separate workspace

**Finding.** The engine compiled to Wasm unchanged, except that bytecount
0.6.9 (used by the engine's framing and by jsonschema for `minLength`/
`maxLength`) compiles its SIMD128 path on every wasm32 build regardless of
target features (`#[cfg(target_arch = "wasm32")]` around
`#[target_feature(enable = "simd128")]` functions). A module containing any
SIMD instruction fails validation on engines without SIMD: Chicory's compiler
refuses it (`Unhandled opcode: I8x16_SPLAT`), and Chicory's SIMD support needs
Java 25.

**Decision.** `crates/fair-bioheaders-tools-wasm` is its own Cargo workspace
(excluded from the main one) with `[patch.crates-io] bytecount = { path =
"vendor/bytecount" }`: the published 0.6.9 with only the three wasm32 `cfg`s
also requiring `target_feature = "simd128"` (and one lint table). The portable
path is then used. Because the patch lives in a separate workspace, the main
`Cargo.lock`, `libfhcore`, the PyO3 wheels, their notices and SBOM are
untouched. A test checks that every package the two lockfiles share has the
same version, so the Wasm build never drifts from the native one.

Gzip (flate2 with zlib-rs), the regex engines (regress, regex-automata),
unicode-normalization and the bundled schemas needed no feature changes.
`json-ld` is linked but unused (the adoption is not called yet) and LTO drops
it.

**Rejected.** Patching in the main workspace (changes the release artifacts'
lockfile and notices for a Wasm-only problem); rewriting the two SIMD
functions in the binary; building with SIMD (Chicory compiler, Java 17/21).

## R5. Binary size

| Build | Raw | gzip -9 |
| --- | --- | --- |
| opt-level 3, thin/fat LTO | 6.20 MB | 1.72 MB |
| **opt-level "s", fat LTO (chosen)** | **4.45 MB** | **1.23 MB** |
| opt-level "z", fat LTO | 3.91 MB | 1.09 MB |

Code is ~75%, data ~25% (the bundled schemas, Unicode and HTML-entity
tables). "s" is chosen over "z" for speed (R6). `wasm-opt` was not used
(no Binaryen in the toolchain); it could take a further 5-15% later.

## R6. Performance (checksumming large files)

| Runtime | Throughput | Startup |
| --- | --- | --- |
| Native engine, main release profile (opt-level 3, thin LTO, sha2 default) | 515 MiB/s | - |
| Native engine, the Wasm crate's profile (opt-level "s", fat LTO, sha2 `force-soft-compact`) | 330 MiB/s | - |
| Node 20.19, Wasm | 288 MiB/s (261 on the first call) | compile 14 ms, engine 46 ms |
| Chicory 1.7.5 compiler (Wasm → JVM bytecode), Java 21 | 72 MiB/s (67 on the first call) | compile ~2.5-4 s per module, then cached |
| Chicory 1.7.5 interpreter | 1.1 MiB/s | - |

How measured (re-checked after review finding 11; the first table said 520
MiB/s native and 263 / 61 MiB/s for Node / Chicory): one 253 MiB synthetic
FASTA (`;~` header block, 80-column sequence lines) held in memory, verify
(SHA-512/256 checksum and framing), five calls in one process, steady-state
figure reported; Intel i7-1165G7 (SHA-NI present but unused by the soft
implementations), Linux, idle machine. Native: `examples/throughput` of the
engine crate (`cargo run --release --example throughput -- FILE`), built
once with the workspace profile and once with
`--features sha2/force-soft-compact --config 'profile.release.opt-level="s"'
--config 'profile.release.lto="fat"'`. Node: `Engine.verify` on a
`Uint8Array`. Chicory: `FhEngine.verify(byte[])` on the bundled module. The
fair comparison for the Wasm overhead is the second native row: Node runs at
about 87% of native code built the same way, Chicory at about 22%.

Two choices made the Chicory figure 8x better than the first build (7.6
MiB/s):

- **sha2's `force-soft-compact`** (a feature the Wasm crate enables; it
  reaches the engine's sha2 through feature unification). The unrolled
  SHA-512 rounds compile to a JVM method over HotSpot's 8,000-byte JIT limit
  (`DontCompileHugeMethods`), so they ran in the bytecode interpreter.
- **opt-level "s"**, which keeps other hot functions under the limit too
  (30 → 61 MiB/s), and costs Node nothing measurable.

So a 3 GB assembly takes about 40 s under Chicory, 10 s under Node and 6 s
natively. Chicory's build-time compiler (its Maven plugin) would remove the
seconds of start-up compilation; that is a packaging choice for the Maven
artifact (R8). A Panama fast path over `libfhcore` remains possible later
(#249) if a JVM user needs native speed.

## R7. Chicory and the features rustc emits

rustc 1.100's default wasm features are bulk-memory, multivalue,
mutable-globals, nontrapping-fptoint, reference-types and sign-ext (MSRV 1.85
emits only multivalue, mutable-globals, reference-types, sign-ext). Chicory
1.7.5 implements all of them in both its interpreter and compiler (its spec
suite is Wasm 2.0), and SIMD only in a separate Java 25 module. CI validates
the module with `wasm-tools validate` restricted to exactly the default
feature set, so a dependency that adds SIMD or another proposal fails the
build rather than a Java user. One function (regex-automata's builder) is too
large for Chicory's compiler and is interpreted; it runs only while a regex is compiled.

## R8. Packaging (designed, not published)

- **npm**: provisional name `@fair-bioheaders/core`. Contents: `index.js` (ES
  module, no dependencies), `index.d.ts`, `fhcore.wasm`, `LICENSE`, the
  third-party notices. Node loads the module with
  `new URL("./fhcore.wasm", import.meta.url)`; browsers with
  `WebAssembly.compileStreaming(fetch(...))`. Version = engine version.
  Publishing with npm provenance from `release.yml` on `core-v*` tags is a
  later slice.
- **Maven**: provisional coordinates `io.github.fair-bioheaders:fair-bioheaders-core-wasm`
  (an `io.github` group needs Sonatype namespace verification of the GitHub
  organisation). A jar with the module as a resource and three small classes
  over Chicory (Apache-2.0) runtime and compiler; Java 17+. Optionally the
  Chicory build-time compiler to ship pre-compiled classes.
- **Notices**: the module statically links the same crates as `libfhcore`
  (plus the patched bytecount); its notices would be generated by
  `cargo-bundle-licenses` over the Wasm workspace, as for the wheels.
- **Downstream**: Tools-Java and Tools-JavaScript would depend on these
  packages and keep their CLIs and conformance suites (a later PR each).

## R9. The chunked strip (slice 1b)

**Question.** A human-genome FASTA (about 3.1 GB) is past every single-call
limit (about 2.1 GB to strip under Node, 1.05 GB under Chicory). Does a
streaming strip need an engine, C ABI or PyO3 change?

**Findings.**

- The C ABI (`fh_engine_strip_file`) and PyO3 (`strip_path`, `strip_stream`)
  already stream: they hand the engine a reader and a writer, and
  `strip_reader` pulls from one and pushes to the other through an internal
  pump (the framer and, for gzip, the decoder; both bounded buffers).
- Wasm cannot use a reader: the host owns the loop and the module cannot
  call back into it mid-call. It needs the push form of the same pump.

**Decision.** Add `Engine::stripper(container) -> Stripper` to the engine,
with `feed(chunk, out) -> consumed` and `finish(out) -> StripSummary`. It is
the existing pump with the engine cloned in (it was borrowed) and a
`Vec<u8>` writer the caller drains after each call: no new strip logic. A
feed pushes its chunk in steps (64 KiB plain, as `strip_reader`'s read
buffer; 1 KiB compressed) and stops once it has released its output budget
(1 MiB), returning what it consumed; the caller feeds the rest again. One
step releases at most 1,032 KiB + 64 KiB (deflate's maximum ratio, plus the
decoder's output buffer), so a feed releases under 2.1 MiB whatever the
ratio. (The first version decoded a whole chunk per feed, so 1 MiB of gzipped
N lines, about 290:1, released about 290 MiB at once and a 4 MiB chunk
trapped: the #290 review, finding 1.) After an
error the `Stripper` is finished (`EngineError::State`). The C ABI (0.6),
PyO3 and their tests are unchanged, so no three-PR ABI procedure is
needed. Wasm exports it as `fh_strip_stream_new/feed/finish` (interface
0.2).

**Evidence.** `crates/fair-bioheaders-tools/tests/strip_stream.rs` streams
every `strip-parity.json` input with its explicit container and with
`auto`, at every chunk size from 1 byte to the whole input (799,642 strips,
plus 6,988 with output budgets of 1 and 64 bytes at four chunk sizes, so
feeds stop early): each equals `strip_reader` reading the same input steps
(payload, summary, or the rejection's diagnostic and `written_bytes`), no
feed releases more than its budget plus one step, and each stripped input
equals `strip_bytes`. On a rejection `written_bytes` always equals the payload
released. For 48 of the 62 rejected (input, container) pairs, how much
payload precedes the rejection varies with the chunk size; this is the
streaming contract (`strip_reader` behaves identically), and the feed that
meets the late header can itself release bytes (in `auto` the sniffed
first 16 bytes, for example). The Wasm parity cases then hold the module
to the native result at chunk sizes 1, 2, 3, 7, 61 and 64 KiB under Node and
Chicory, plus truncated and bad-CRC gzip (rejected only at `finish`, after
the whole payload) and an 8 MiB gzip of N lines fed in 64 KiB chunks (several
feeds per chunk).

**Memory.** The host copies each chunk into linear memory once and calls
feed on what is left until it is consumed; each call's released payload
(under 2.1 MiB) is copied out. The pump keeps a few bytes of framing state,
the decoder's window and the header block. Under Node a 3.2 GB FASTA (1 MiB
chunks) and a 3 GB gzip of N lines (11 MB compressed, fed as one chunk), and
under Chicory a 2.5 GB FASTA and a 2.6 GB such gzip (4 MiB chunks), end with
linear memory at most 32 MiB (the tests assert it).
