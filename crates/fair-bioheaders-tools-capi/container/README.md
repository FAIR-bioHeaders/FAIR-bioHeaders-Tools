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

**Measured shared-library constraint (2026-12-02, this candidate's pinned
toolchain 1.100.0, alpine3.22 builder, both x86_64 and aarch64):** the Rust
toolchain refuses to produce a `cdylib` for `*-linux-musl` targets
(`dropping unsupported crate type cdylib`), with or without crt-linkage
flags. The C-ABI artifact the core can actually offer on Alpine is the
**static library** `libfhcore.a` plus `fhcore.h`; the image ships exactly
that. Wrapper images link it at build time into their own language
extension; nothing here claims a `dlopen`-able Alpine `.so`, and a glibc
`.so` must not be copied into a musl runtime (maintainer direction).

## Final image contents (candidate)

| Path | Purpose |
| --- | --- |
| `/usr/local/lib/libfhcore.a` | the only compiled artifact the core offers on musl (C ABI static library) |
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
  git revision passed as `CORE_REVISION` and recorded in `PROVENANCE`.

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
artifacts fail the identity check. Fixtures under `container/fixtures/` are
derived from the reviewed `examples/example.fhr.fasta`.

## Platform claims

Only platforms actually BUILT AND EXECUTED may be claimed; record per run:
image architecture, compressed + unpacked size, layer inventory, `ldd` of
the artifact, and the absence of build tooling in the final image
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
  core revision; link-test against `libfhcore` symbols/ABI, not file
  existence.
* **Tools-R (#29) / Julia (#21) / Perl (#2):** compile your extension against
  `/usr/local/include/fhcore.h`, linking `/usr/local/lib/libfhcore.a` at
  YOUR build stage (musl); assert ABI 0.x at startup; never mix a
  glibc-compiled binding into this musl base.
* **Nextflow (#43):** launcher-only use; task containers keep their own
  dependencies.
* **JavaScript:** independent; does not consume this base.

Until crates.io/registry publication and an official registry destination
exist (#210), the tag `fh-core-alpine:candidate-<revision>` is a local
CI artifact only.
