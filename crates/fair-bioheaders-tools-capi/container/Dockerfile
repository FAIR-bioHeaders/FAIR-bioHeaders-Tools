# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Alpine runtime-container CANDIDATE for the shared Rust core
# (FAIR-bioHeaders-Tools #210 container slice; maintainer direction
# 2026-12-01). Lives in the Rust-owned crate that produces the artifact;
# the Python-owned root `Dockerfile` and `docker/` are untouched.
#
# This candidate deliberately ships the C ABI STATIC LIBRARY and header.
# The default musl build drops cdylib with static CRT linkage. That is not
# an unconditional compiler limitation: a minimal native-aarch64 probe on
# pinned Rust 1.100.0 produced a cdylib with -C target-feature=-crt-static.
# Full FH-core shared-library delivery is not qualified by that probe.
# No CLI or shared-library runtime support is claimed by this candidate.
#
# Build via container/build-and-verify.sh (git-tracked context only).
#
# Pinned inputs (digest is the contract; tags for readability):
ARG BUILDER=rust:1.100.1-alpine3.22@sha256:419cec9d3164c20ff947f01dc63ac3f0c826d8dadb04946099353b05526ebfb5
ARG RUNTIME=alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f

# ---------------------------------------------------------------- build
# Cargo, rustc, C toolchains and crate sources stay in this stage.
# `rust-toolchain.toml` pins the exact release toolchain (1.100.0)
# regardless of the builder tag's patch level; the check below proves it.
FROM ${BUILDER} AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
RUN set -eux; \
    rustup show active-toolchain 2>/dev/null | grep -E '^1\.100\.0(-| )'; \
    cargo build --release -p fair-bioheaders-tools-capi --locked; \
    test -f target/release/libfhcore.a; \
    ar t target/release/libfhcore.a | head -3

# Read identity from the SAME compiled archive, not Docker ARG defaults.
# This helper and its cross-version regression remain build-only.
FROM build AS identity
RUN set -eux; \
    rustc --edition 2024 --test \
      crates/fair-bioheaders-tools-capi/container/identity.rs -o /identity-test; \
    /identity-test; \
    rustc --edition 2024 -O \
      crates/fair-bioheaders-tools-capi/container/identity.rs \
      -L native=/src/target/release -l static=fhcore -l dylib=m -o /fh-identity; \
    /fh-identity > /artifact-identity

# The acceptance harness compiles HERE, linking the SAME archive the image
# installs; the binary then runs inside the candidate to prove the
# installed artifact (header + archive identities are pinned in
# PROVENANCE and re-checked at runtime). Never part of the candidate.
# Its build-time archive and header hashes are embedded into the harness.
FROM build AS harness
RUN set -eux; \
    archive_sha256="$(sha256sum /src/target/release/libfhcore.a | cut -d' ' -f1)"; \
    header_sha256="$(sha256sum /src/crates/fair-bioheaders-tools-capi/include/fhcore.h | cut -d' ' -f1)"; \
    FH_EXPECTED_ARCHIVE_SHA256="$archive_sha256" \
    FH_EXPECTED_HEADER_SHA256="$header_sha256" \
      rustc --edition 2021 -O -C codegen-units=1 \
        crates/fair-bioheaders-tools-capi/container/acceptance/main.rs \
        -L native=/src/target/release \
        -l static=fhcore \
        -l dylib=m \
        -o /fh-acceptance

# ------------------------------------------------------------ candidate
# Final runtime: ONLY the selected compiled artifact (static archive + C
# header for wrapper builds), the license/notices distribution must carry
# (project MPL-2.0 + historical USDA record, the preserved upstream CPython
# PSF-2.0 text for the microdata tables, and the cargo-bundle-licenses
# report for this artifact's dependency graph), and provenance. No
# compilers, Cargo, sources, caches, on-disk schemas (the contract bundle
# is compiled in, digest-pinned) or test tooling.
FROM ${RUNTIME} AS candidate
ARG CORE_REPOSITORY=https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools
ARG CORE_REVISION=unknown
ARG BUILDER
ARG RUNTIME
COPY --from=build /src/target/release/libfhcore.a /usr/local/lib/libfhcore.a
COPY crates/fair-bioheaders-tools-capi/include/fhcore.h /usr/local/include/fhcore.h
COPY LICENSE /usr/local/share/licenses/libfhcore/LICENSE
COPY crates/fair-bioheaders-tools/licenses/CPYTHON-3.13.16-LICENSE.txt \
     /usr/local/share/licenses/libfhcore/CPYTHON-3.13.16-LICENSE.txt
COPY crates/fair-bioheaders-tools-capi/container/notices/THIRD-PARTY-LICENSES.yaml \
     /usr/local/share/licenses/libfhcore/THIRD-PARTY-LICENSES.yaml
COPY --from=identity /artifact-identity /tmp/fh-artifact-identity
RUN set -eux; \
    mkdir -p /usr/local/share/doc/libfhcore; \
    { \
      echo "artifact=libfhcore.a (C ABI static library; library-only base)"; \
      echo "no_native_cli=the core offers no CLI on any platform as of this revision"; \
      echo "linkage=static archive selected for this candidate; full FH-core musl shared-library delivery unqualified"; \
      echo "core_repository=${CORE_REPOSITORY}"; \
      echo "core_revision=${CORE_REVISION}"; \
      cat /tmp/fh-artifact-identity; \
      echo "builder=${BUILDER}"; \
      echo "runtime=${RUNTIME}"; \
      echo "arch=$(uname -m)"; \
      echo "libc=musl"; \
      echo "archive_sha256=$(sha256sum /usr/local/lib/libfhcore.a | cut -d' ' -f1)"; \
      echo "header_sha256=$(sha256sum /usr/local/include/fhcore.h | cut -d' ' -f1)"; \
    } > /usr/local/share/doc/libfhcore/PROVENANCE; \
    rm /tmp/fh-artifact-identity

# ---------------------------------------------------- acceptance overlay
# `--target acceptance` = candidate + harness + fixtures. Candidate bytes
# are unchanged, so the harness exercises EXACTLY the installed artifact
# (the same libfhcore.a and fhcore.h consumers bind against). Build-only;
# never published or used as a base.
FROM candidate AS acceptance
COPY --from=harness /fh-acceptance /usr/local/libexec/fh-acceptance/acceptance
COPY crates/fair-bioheaders-tools-capi/container/fixtures/ /opt/fh-acceptance/
RUN /usr/local/libexec/fh-acceptance/acceptance
CMD ["/usr/local/libexec/fh-acceptance/acceptance"]
