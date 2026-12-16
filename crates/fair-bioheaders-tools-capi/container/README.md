# Alpine runtime-container candidate — `libfhcore` shared base

Tools #210 container slice (maintainer direction 2026-12-01): the minimal
**Alpine-based shared Rust runtime base** that the language wrapper images
derive from by **digest pin**. This is a REVIEWABLE CANDIDATE produced by
source PR only: no image is pushed, published, released or deployed here,
and nothing in this directory changes the Python-owned root `Dockerfile`
or `docker/` (migration protections preserved; this file lives inside the
Rust-owned `fair-bioheaders-tools-capi` crate whose artifact it packages).

## What the current core actually offers (and what this image therefore is)

The Rust workspace ships **libraries only**: the `fair-bioheaders-tools`
engine crate, the `fair-bioheaders-tools-bundles` digest-pinned contract
bundle (compiled into the artifacts — there is no runtime schema directory
to ship and the engine reads no environment variables and does no network
access), the `libfhcore` C ABI and the PyO3 wheel crate. **There is no
native Rust CLI in the core today**, so this candidate is honestly a
**library-only base**; no CLI is invented and the Python toolkit is not
copied into it. A future native CLI (crates.io plan, #210) would supersede
this statement and the image contents together, in its own reviewed change.

**Static delivery is a candidate choice, not a musl compiler restriction.**
The default build uses static CRT linkage and drops the cdylib crate type.
A minimal native-aarch64 probe in the pinned Alpine builder, using exact
Rust 1.100.0 and `--crate-type cdylib -C target-feature=-crt-static`, did
produce a shared object (as did builder-default 1.100.1). That probe does
not qualify the complete FH-core C ABI, its runtime dependencies, other
architectures, or any language wrapper as shared-library-ready.

This candidate selects **`libfhcore.a` plus `fhcore.h`**. A future musl
shared-library delivery needs its own full-library build/load/ABI/native
acceptance evidence. No glibc `.so` may be copied into a musl runtime.
Wrapper owners retain their accepted binding design; this static link
base is not automatically a dlopen-able provider for FFI::Platypus or Julia.

## Final image contents (candidate)

| Path | Purpose |
| --- | --- |
| `/usr/local/lib/libfhcore.a` | the C ABI static archive selected for this candidate |
| `/usr/local/include/fhcore.h` | cbindgen header (generated with the crate; consumers compile against it) |
| `/usr/local/share/licenses/libfhcore/LICENSE` | project MPL-2.0 + preserved historical USDA notice |
| `/usr/local/share/licenses/libfhcore/CPYTHON-3.13.16-LICENSE.txt` | upstream PSF-2.0 text for the microdata table data (PR #255) |
| `/usr/local/share/licenses/libfhcore/THIRD-PARTY-LICENSES.yaml` | `cargo-bundle-licenses` 5.0.0 report over the C-API dependency graph (committed; CI regenerates and compares) |
| `/usr/local/share/doc/libfhcore/PROVENANCE` | exact identities: core repo/revision, engine version, ABI, pinned builder/runtime digests, arch/libc, artifact SHA-256 |

Cargo, rustc, C compilers, crate sources, the registry cache and the
acceptance harness never enter the candidate stage (the harness exists
only in the `acceptance` overlay target and in build stages).

## Pins

* builder `rust:1.100.1-alpine3.22@sha256:419cec9d…6ebfb5`, with the
  repo's `rust-toolchain.toml` forcing the exact **1.100.0** release
  toolchain (verified during the build);
* runtime `alpine:3.22@sha256:49340b34…e898f`;
* sources: `--locked` over the committed `Cargo.lock`, built from an exact
  git revision passed as `CORE_REVISION` and recorded in `PROVENANCE`;
* engine version and ABI: `identity.rs` links the same compiled archive
  installed by the candidate and queries `fh_engine_version` / `fh_abi_*`.
  Its build-stage output supplies PROVENANCE; no engine/ABI Docker ARG can
  override it. A standalone regression links a different-version provider
  (engine 41.42.43-probe, ABI 7.9) to guard against fixed current literals.
  The independent acceptance executable checks the stamped identity again.

## Build and acceptance

```bash
# from the repository root — builds the candidate, the acceptance overlay
# (candidate + harness; candidate bytes unchanged), runs the Rust-native
# harness against the INSTALLED library, then measures:
bash crates/fair-bioheaders-tools-capi/container/build-and-verify.sh
```

The harness (`container/acceptance/main.rs`, Rust-native, linked against
exactly the installed `libfhcore.a` and executed INSIDE the candidate — no
second copy, import-only checks would be insufficient) must pass all eight
checks: ABI/engine identity, installed archive/header hashes and their
PROVENANCE values against build-time hashes, capability inventory, full
`Verify` (all layers incl. exact-byte checksum) of a valid FH* FASTA,
metadata `Validate`, PROVENANCE agreement with the linked artifact, one-byte
payload tamper → INVALID with checksum mismatch, and broken metadata →
schema FAIL. The build script also checks that missing or corrupted installed
artifacts fail the identity check, and that a forged engine version in
PROVENANCE fails the separate agreement check. Fixtures under `container/fixtures/` are
derived from the reviewed `examples/example.fhr.fasta`.

## Platform claims

Only platforms actually BUILT AND EXECUTED may be claimed; record per run:
image architecture, compressed + unpacked size, layer inventory, static archive/header identity, and the absence of build tooling in the final image
(`build-and-verify.sh` prints all of these). The local candidate and the
CI job each claim their own architecture; no multi-arch manifest list and
no other libc/runtime combination is claimed by this candidate.

## Consumer handoff (wrappers)

Derive from the **candidate image digest** (never a floating tag), then add
your own language runtime and installed wrapper in YOUR image — the core
base ships no Python/R/Julia/Perl runtime:

```dockerfile
FROM <registry>/fairbioheaders/core-alpine@sha256:<candidate-digest> AS base
# + your language runtime + installed native wrapper (musl build!)
```

* **Tools-Python (#2):** the wheel must be the **musl** build of the same
  core revision; exercise the actual installed PyO3 binding/native API, not file existence.
  PyO3 consumes the Rust API; this base does not change that design.
* **Tools-R (#29):** retain the accepted extendr/Rust API architecture;
  qualify its own musl package/runtime build rather than treating this
  C-ABI archive as an already-installed R binding.
* **Julia (#21) / Perl (#2):** their accepted C-ABI loading paths require a
  qualified compatible provider. A static archive alone cannot be loaded
  by `dlopen`; a build-time adapter or shared-library delivery must be
  separately designed and tested. For accepted static-link consumers,
  use `fhcore.h` and `libfhcore.a` in YOUR build stage and assert ABI 0.x.
  Never mix a glibc-compiled binding into this musl base.
* **Nextflow (#43):** launcher-only use; task containers keep their own
  dependencies.
* **Tools-JavaScript:** consumes the shared engine through the published
  `@fair-bioheaders/core` WebAssembly package, not this container base or its
  static archive/C ABI. Check the JavaScript repository for its Node.js setup,
  async API and separately staged JavaScript rules.

Until crates.io/registry publication and an official registry destination
exist (#210), the tag `fh-core-alpine:candidate-<revision>` is a local
CI artifact only.
