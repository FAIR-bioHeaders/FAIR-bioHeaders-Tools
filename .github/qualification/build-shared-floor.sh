#!/usr/bin/env bash
# Run on a native Linux x86_64 Docker host with a clean exact-tag checkout.
set -euo pipefail
core_dir=$(cd "${1:?expected exact-tag checkout}" && pwd -P)
mkdir -p "${2:?expected dedicated artifact directory}"
artifact_dir=$(cd "$2" && pwd -P)
core_sha=b1f1468eee8a6594a2d699137780fcca90faa74a
image=quay.io/pypa/manylinux_2_28_x86_64@sha256:d325f4e0a9735c2dd2f37e20ebd5e3c062ad21de0f33cdb8b932d094662f0c05
test "$(uname -s):$(uname -m)" = Linux:x86_64
test "$(docker info --format '{{.Architecture}}')" = x86_64
test "$(git -C "$core_dir" rev-parse HEAD)" = "$core_sha"
test "$(git -C "$core_dir" rev-parse 'core-v0.6.0^{commit}')" = "$core_sha"
test -z "$(git -C "$core_dir" status --porcelain)"
test -z "$(ls -A "$artifact_dir")"
git -C "$core_dir" archive "$core_sha" | docker run --rm -i \
  --mount "type=bind,src=$artifact_dir,dst=/artifact" \
  -e CORE_SHA="$core_sha" -e BUILD_IMAGE="$image" "$image" bash -euo pipefail -c '
    test "$(uname -m)" = x86_64
    test "$(getconf GNU_LIBC_VERSION)" = "glibc 2.28"
    mkdir /tmp/core-source
    tar -xf - -C /tmp/core-source
    cd /tmp/core-source
    export RUSTUP_HOME=/tmp/fh-rustup CARGO_HOME=/tmp/fh-cargo
    export CARGO_TARGET_DIR=/tmp/fh-target RUSTUP_AUTO_INSTALL=0
    installer=/tmp/fh-rustup-init.sh
    curl -fsSL https://sh.rustup.rs -o "$installer"
    sh "$installer" -y --no-modify-path --profile minimal --default-toolchain none
    export PATH="$CARGO_HOME/bin:$PATH"
    export RUSTUP_TOOLCHAIN=1.100.0
    rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --no-self-update
    {
        printf "core=%s\nimage=%s\n" "$CORE_SHA" "$BUILD_IMAGE"
        uname -sm
        getconf GNU_LIBC_VERSION
        rustc -Vv
        cargo --version
        cc --version
    } > /artifact/build-environment.txt
    cargo build --locked --release -p fair-bioheaders-tools-capi --lib --target x86_64-unknown-linux-gnu
    cp "$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release/libfhcore.so" /artifact/
    cp crates/fair-bioheaders-tools-capi/include/fhcore.h /artifact/
    cd /artifact
    sha256sum libfhcore.so fhcore.h > SHA256SUMS
    printf "%s  fhcore.h\n" 04e2bdc667251ffcd7c492ed3af922aed4b0f68709d6592c216ade2b8b8803b3 | sha256sum -c -
    file libfhcore.so > elf.txt
    readelf -h -d --version-info libfhcore.so >> elf.txt
    ldd libfhcore.so >> elf.txt
    grep -q "Library soname: \[libfhcore.so.0\]" elf.txt
    ! grep -q "not found" elf.txt
    glibc_floor=$(sed -nE "s/.*Name: GLIBC_([0-9.]+).*/\1/p" elf.txt | sort -Vu | tail -1)
    test -n "$glibc_floor"
    test "$(printf "%s\n" 2.28 "$glibc_floor" | sort -V | tail -1)" = 2.28
    printf "highest_glibc_symbol_version=%s\n" "$glibc_floor" >> build-environment.txt
  '
(cd "$artifact_dir" && sha256sum -c SHA256SUMS)
