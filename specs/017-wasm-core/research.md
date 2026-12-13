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
change. A chunked vitalStats is not as cheap: `vital_stats_reader` fed the
statistics in the reference's fixed windows from inside the pull loop, so a
push form needed an engine change (T013e, 0.8): `Engine::vital_stats_stream`,
a state machine fed byte slices (the strip pump in windowed mode feeding the
statistics at each window), which `vital_stats_reader` and
`vital_stats_bytes` are now built on. Windows are the consecutive 1 MiB
slices of the decompressed input wherever the chunks fall; a full window
inside a chunk is framed in place and only a partial one is held, and the
statistics no longer copy their input, so a stream's memory is one window,
its payload and the contig and scaffold length lists. Equivalence: the
parity manifest (the reference's outputs), a chunk-boundary differential
(every parity input, gzip and BGZF, inputs across the windows, at many
splits, against the whole input), the old `FastaStats` against the new one
over 20,000 shaped inputs at random splits, and old-engine PyO3 against the
new one (bytes and path) and the module (whole and chunked) over 8,798
inputs; and 4.5 GiB, plain and gzip, under Node equal to PyO3 in 7.81 MiB (plain)
and 8.31 MiB (gzip) of linear memory. Slice 2b (0.4) adds combine and
convert on whole inputs only: combine hashes the stripped sequence behind
the placeholder header and then writes it behind the stamped one, two
passes over the sequence that `combine_path` makes by reading the file
twice. T013h (0.10) adds the chunked convert: the verify stream, which
holds the header block and never the body, with convert's writer at its
finish; its feeds and finish reserve room as the other streams' do, so
it, `fh_verify_bytes` and `fh_convert_bytes` run out as `FH_E_RANGE`.
T013f (0.9) adds the chunked combine: both passes become push
state machines on the strip pump (`Engine::combine_stream`), which
`combine_path` now runs over 64 KiB reads, and the host feeds the
sequence twice. Pass 1 consumes each chunk whole (it releases nothing);
pass 2's output is bounded per call as the strip stream's (1 MiB budget,
one step past it), the host refeeding what a call did not consume. The
passes' agreement is checked as natively, by a keyed digest and length of
the stripped stream. A stream holds the record and its header, the gzip
decoder, the framer's header lines, a GFF3 lead of at most `header_bytes`
+ 16 bytes and one call's output, sized before the call: a 4.5 GiB FASTA
combines in 6.7 MiB of linear memory under Node. Equivalence: main's
PyO3 and C ABI against the new ones over 496 adversarial cases (outputs,
documents, messages identical); the stream against `combine_path` over
the parity manifest and 186 synthetic sequences at many splits and output
budgets; every combine parity case replayed as a stream in both hosts. A
chunked convert (the verify stream plus the writer) is left for a
follow-up: the verify stream's memory in Wasm is not yet bounded the
same way. Slice 2c (0.6) adds parent links on whole inputs only: the
check reads the target and every parent whole (a parent twice, once for
its report and once for the reference reader's view), as the engine's
`verify_parent_links_sources` does; there is nothing to stream. T013d
(0.7) adds the FHGM model check on whole inputs only, for the same reason:
the reference reads the carrier and each predecessor whole (its header for
the records and the checksum, its rows for the K4/K5 inventory), and so
does the engine. Wasm memory is at most 4 GiB and never shrinks: hosts should stream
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

## R8. Packaging (names decided 2026-12-07; built, not published)

- **npm** `@fair-bioheaders/core`: `index.js` (ES module, no dependencies),
  `index.d.ts`, `fhcore.wasm`, a README, `LICENSE`, the notices, the
  supplement and the CPython licence. `FhCore.load()` with no argument
  loads `new URL("./fhcore.wasm", import.meta.url)`: read from disk under
  Node, `WebAssembly.compileStreaming(fetch(...))` in browsers (falling back
  to the bytes when the server's content type is not `application/wasm`).
  Version = engine version.
- **Maven** `io.github.fair-bioheaders:fair-bioheaders-core-wasm` (an
  `io.github` group needs Central Portal namespace verification of the
  GitHub organisation): a jar with the module, its build-time translation
  (R10) and the host classes over Chicory (Apache-2.0) runtime and compiler;
  Java 17+; the licence files in `META-INF/`; a sources jar, a javadoc jar
  and the POM fields Central requires.
- **Notices**: the module statically links the same crates as `libfhcore`
  (plus the patched bytecount); `cargo-bundle-licenses` 5.0.0 over the Wasm
  workspace writes its notices. The 26 crates that ship no licence text are
  the same in both workspaces, so the Python crate's supplement fills them.
- **Release**: `packaging/build.sh` builds the six artifacts from one module;
  `engine_release.py check-wasm` checks them; `wasm.yml` installs and runs
  both packages and dry-runs `npm publish`; `release.yml` attaches them to
  the GitHub Release under its SHA256SUMS and attestations, with a CycloneDX
  SBOM of the Wasm workspace. Publishing to npm and Maven Central is a
  maintainer step from those files (release/ENGINE-RELEASE.md).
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

## R10. The JVM's compiled mode: build-time translation, cold and warm

**Decision (David, Tools#249, 2026-12-07).** Chicory's compiled mode is the
mode for production-sized files, with an initial target of at least 50
MiB/s warm verify on the R6 fixture and host, cold start recorded
separately, on Java 17 and 21. The interpreter stays available.

**What changed.** `FhCore.load()` already used the compiler, but at run
time: the first instance in a JVM parsed the 4.4 MB module and translated it
to JVM bytecode (about 3 to 4 s on an idle host). The jar now carries that
translation, made at build time by Chicory's Maven plugin
(`chicory-compiler-maven-plugin` 1.7.5; the `FhcoreModule*` classes, 6.0 MB
uncompressed, and `FhcoreModule.meta`, the module without its code, 1.4 MB).
`FhCore.load()` uses it; `new FhCore(module, true)` still translates at run
time (any module, such as the fault-injection build the tests use), and
`FhCore.loadInterpreted()` runs the interpreter. The jar grows from 1.3 MB
to 3.5 MB. The parity replay runs with any of the three
(`-Dfhcore.mode`); CI runs it with the build-time translation, and an API
test requires the three to agree.

**Measured.** The R6 fixture (the 253 MiB FASTA, verify, whole input) and
host (i7-1165G7, Linux), Temurin 17.0.21.1 and 21.0.13.1, Chicory 1.7.5,
`Throughput` in the test sources: one fresh JVM per line, six calls, warm =
the median of calls 2-6. Cold = parse `fhcore.wasm` (not needed by the
build-time translation) + build the instance + the engine + a first 4 KiB
verify; JVM start and reading the file are excluded. The host was not idle
(other work held the load average at 2 to 3.7), so the three rounds were
interleaved and every figure is a range over them; an earlier quieter run is
given for comparison.

| Java | Mode | Cold | Warm verify |
| --- | --- | --- | --- |
| 17 | build-time translation (`load()`) | 1.3-1.5 s | 51.5-59.7 MiB/s |
| 17 | run-time translation | 5.3-6.1 s | 50.8-59.2 MiB/s |
| 21 | build-time translation (`load()`) | 1.3-1.8 s | 49.8-59.5 MiB/s |
| 21 | run-time translation | 4.8-6.9 s | 51.9-60.0 MiB/s |
| 17 | interpreter (8 MiB) | 4.7 s | 0.9 MiB/s |
| 21 | interpreter (8 MiB) | 4.5 s | 1.0 MiB/s |

Earlier the same day, with a load average under 2: run-time translation 3.1
s cold and 71.5-73.9 MiB/s warm on Java 21, 4.0-4.3 s and 73.3-73.4 MiB/s on
Java 17 (the R6 figure, 72 MiB/s, reproduced). The two translations run the
same generated code, so their warm throughput is the same within noise;
only the start differs. Of the build-time translation's cold start, about
0.4 s is loading the translated classes and 0.9-1.2 s building the engine
(the bundled schemas and regexes, which runs in the module whichever mode).
The interpreter starts no faster: building the engine alone takes it over
3 s.

**Against the target.** At least 50 MiB/s is met with margin on the R6 host
when it is quiet (72-74 MiB/s on Java 17 and 21) and, under heavy
contention from other processes, by 11 of the 12 medians; the lowest was
49.8 MiB/s. A 3 GB assembly takes about 40-60 s to verify on the JVM. CI's
Chicory jobs print the same measurement on a 64 MiB file for each Java
(report only: shared runners vary).
