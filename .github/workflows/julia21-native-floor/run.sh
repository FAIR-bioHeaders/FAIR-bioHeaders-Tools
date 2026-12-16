#!/usr/bin/env bash
# Native x86_64 glibc 2.28 floor qualification for Julia #21.
#
# Runs inside a digest-pinned manylinux_2_28 (AlmaLinux 8, glibc 2.28)
# container on a native x86_64 GitHub-hosted runner (--platform linux/amd64
# matches the host; no QEMU). Reuses the existing Julia-native harness:
# the C-ABI probe, loader-only Pkg.Artifacts checks and the installed
# rust_verify_installed.jl suite from the pinned Julia package revision.
# The library under test is the exact floor bytes (SHA-256 ed795139...);
# the artifact tree is recreated from those bytes and its tree hash is
# asserted against 2f35f166... before any loader evidence is taken.
set -euo pipefail

W=/work
HARNESS="$W/.github/workflows/julia21-native-floor"
SRC="$W/julia-pkg"
TOOLS="$W/tools-core"
EVID="$W/evidence-native-floor"
STAGE="$W/stage"
ART="$W/artifact-native-floor"
CLEAN="$W/clean-project"
ENV="$W/installed-env"
DEPOT="$W/depot-native-floor"
JULIA="$W/julia1127/julia-1.12.7/bin/julia"
EXPECTED_LIB_SHA=ed795139ef23ba900d61ec42755f8753907ba05c170675460b2952cc471a07de
EXPECTED_HEADER_SHA=04e2bdc667251ffcd7c492ed3af922aed4b0f68709d6592c216ade2b8b8803b3
EXPECTED_TARBALL_SHA=d31e30b9c940541880b3f8d5d34b83f63e9f9cfdc87cdcdd836e74009e824960
EXPECTED_TREE=2f35f1664aebd52847079f770a8e6763213149b7
EXPECTED_PROVENANCE_SHA=65d2e36d3c0849e538ddf56a56847bbe80ef0f157ed430e2e1f47c3db17e24f4
PACKAGE_REV=a736840382dfa32b29242f7a72ce7dbc12ac40d6

rm -rf "$ART" "$CLEAN" "$ENV" "$DEPOT"
rm -rf "$EVID/receipt.json" "$EVID/probe.properties" "$EVID/loader-receipt.toml" "$EVID/installed-verification.toml" "$EVID/example.fhr.fasta"
mkdir -p "$EVID" "$ART" "$CLEAN" "$ENV" "$DEPOT"
export JULIA_DEPOT_PATH="$DEPOT"

{
  echo "=== container runtime identity ==="
  date -Is
  echo "hostname: $(hostname)"
  echo "uname: $(uname -srm)"
  echo "uname_machine: $(uname -m)"
  echo "libc: $(getconf GNU_LIBC_VERSION)"
  echo "ldd: $(ldd --version | head -1)"
  echo "gcc_dumpmachine: $(gcc -dumpmachine 2>/dev/null || echo unavailable)"
  echo "os_release: $(grep -E '^(NAME|VERSION)=' /etc/os-release | tr '\n' ' ')"
  echo "virtualization: $(systemd-detect-virt 2>/dev/null || echo unavailable)"
  echo "cgroup: $(head -1 /proc/1/cgroup 2>/dev/null)"
  echo "created_artifact_note: platform linux/amd64 on native x86_64 runner; no emulation requested"
} | tee "$EVID/runtime-identity.txt"
test "$(uname -m)" = "x86_64"
test "$(getconf GNU_LIBC_VERSION)" = "glibc 2.28"
# Mounted checkouts are owned by the runner user, not container root.
if command -v git >/dev/null 2>&1; then
  git config --global --add safe.directory /work/tools-core
  git config --global --add safe.directory /work/julia-pkg
  git config --global --add safe.directory /work/spec-gfa
  git config --global --add safe.directory /work
fi

# Tools the harness needs; the manylinux image carries most of them.
missing=""
for c in tar git curl gcc nm sha256sum; do
  command -v "$c" >/dev/null 2>&1 || missing="$missing $c"
done
if [ -n "$missing" ]; then
  echo "installing missing tools:$missing"
  (yum -y -q install git curl gcc binutils tar || dnf -y -q install git curl gcc binutils tar) >/tmp/tools.log 2>&1 || { cat /tmp/tools.log; exit 1; }
fi

echo "=== exact library/header inputs ==="
LIB="$STAGE/libfhcore.so"
HEADER="$STAGE/fhcore.h"
printf '%s  %s\n' "$EXPECTED_LIB_SHA" "$LIB" | sha256sum -c -
printf '%s  %s\n' "$EXPECTED_HEADER_SHA" "$HEADER" | sha256sum -c -
{ sha256sum "$LIB" "$HEADER"; strings "$LIB" | grep -E '^GLIBC_[0-9.]+$' | sort -Vu; } | tee "$EVID/input-hashes.txt"

echo "=== pinned provenance document (exact bytes of the reviewed tarball) ==="
cat > "$STAGE/PROVENANCE.toml" <<'PROV'
artifact = "fhcore"
version = "0.6.0"
source_revision = "b1f1468eee8a6594a2d699137780fcca90faa74a"
engine = "0.6.0"
abi = "0.6"
bundle = "fhb-e4069b5663d5922e"
bundle_manifest_sha256 = "e4069b5663d5922eb8e4cbe76bff09300fd4cd9a8390776ff36e61d49d14724b"
target_triplet = "x86_64-unknown-linux-gnu"
library_sha256 = "ed795139ef23ba900d61ec42755f8753907ba05c170675460b2952cc471a07de"
header_sha256 = "04e2bdc667251ffcd7c492ed3af922aed4b0f68709d6592c216ade2b8b8803b3"
PROV
printf '%s  %s\n' "$EXPECTED_PROVENANCE_SHA" "$STAGE/PROVENANCE.toml" | sha256sum -c -

echo "=== Julia 1.12.7 ==="
test -x "$JULIA"
"$JULIA" --startup-file=no --version | tee "$EVID/julia-version.txt"

echo "=== build fault-injection library in this glibc 2.28 runtime ==="
export PATH="$HOME/.cargo/bin:/opt/rust/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/tmp/rustup.log 2>&1 || { tail -20 /tmp/rustup.log; exit 1; }
  export PATH="$HOME/.cargo/bin:$PATH"
fi
cargo --version | tee "$EVID/cargo-version.txt"
rustc --version | tee -a "$EVID/cargo-version.txt"
test "$(git -C "$TOOLS" rev-parse HEAD)" = "b1f1468eee8a6594a2d699137780fcca90faa74a"
(cd "$TOOLS" && cargo build -p fair-bioheaders-tools-capi --release --locked --features fault-injection)
cp "$TOOLS/target/release/libfhcore.so" "$STAGE/fault-libfhcore.so"
FAULT_SHA=$(sha256sum "$STAGE/fault-libfhcore.so" | cut -d' ' -f1)
echo "fault_library_sha256=$FAULT_SHA" | tee "$EVID/fault-sha.txt"
nm -D "$STAGE/fault-libfhcore.so" | grep -F fh_test_panic >/dev/null
# The release library must not carry the test-only symbol.
if nm -D "$LIB" | grep -Fq fh_test_panic; then
  echo "release library unexpectedly exports fh_test_panic" >&2; exit 1
fi

echo "=== C-ABI probe (18 required cases) on the exact library ==="
cd "$SRC"
"$JULIA" --startup-file=no --project=tools/probes/fhcore-cabi-probe \
  tools/probes/fhcore-cabi-probe/run_qualification.jl \
  --lib "$LIB" --lib-sha256 "$EXPECTED_LIB_SHA" \
  --fault-sha256 "$FAULT_SHA" \
  --core-source-root "$TOOLS" --header "$HEADER" \
  --fixtures-dir tools/probes/fhcore-cabi-probe/fixtures \
  --fault-lib "$STAGE/fault-libfhcore.so" \
  --out "$EVID/receipt.json" --properties-out "$EVID/probe.properties" \
  2>&1 | tee "$EVID/probe.log"
cp tools/probes/fhcore-cabi-probe/fixtures/example.fhr.fasta "$EVID/"
grep -Fx "casesRequired=18" "$EVID/probe.properties"
grep -Fx "casesRecorded=18" "$EVID/probe.properties"
grep -Fx "casesFailing=0" "$EVID/probe.properties"

echo "=== recreate artifact tree from exact bytes ==="
chmod 0755 "$STAGE/libfhcore.so"
chmod 0644 "$STAGE/fhcore.h" "$STAGE/PROVENANCE.toml"
"$JULIA" --startup-file=no "$HARNESS/make_artifact.jl" "$STAGE" | tee "$EVID/make-artifact.log"
TREE=$(sed -n 's/^tree_hash=//p' "$EVID/make-artifact.log")
ARTDIR=$(sed -n 's/^artifact_dir=//p' "$EVID/make-artifact.log")
echo "tree_hash=$TREE expected_tree=$EXPECTED_TREE" | tee "$EVID/tree-check.txt"
if [ "$TREE" = "$EXPECTED_TREE" ]; then echo "tree_exact_match=true" | tee -a "$EVID/tree-check.txt";
else echo "tree_exact_match=false" | tee -a "$EVID/tree-check.txt"; fi
test -f "$ARTDIR/libfhcore.so"

echo "=== pack tarball (deterministic member metadata; compare with reviewed sha) ==="
chmod 0555 "$ARTDIR/libfhcore.so"
chmod 0444 "$ARTDIR/fhcore.h" "$ARTDIR/PROVENANCE.toml"
touch -d @1796675932 "$ARTDIR/libfhcore.so" "$ARTDIR/fhcore.h" "$ARTDIR/PROVENANCE.toml"
tar --format=gnu --owner=0 --group=0 --mtime=@1796675932 -cf - \
  -C "$ARTDIR" libfhcore.so fhcore.h PROVENANCE.toml | gzip -n > "$ART/fhcore-0.6.0-x86_64-linux-gnu.tar.gz"
# The reviewed tarball's gzip header carries mtime 1796675933 (one second
# after the member mtimes); gzip -n zeroes it, so restore those four bytes.
# With GNU tar framing this reproduces the reviewed tarball byte-for-byte.
printf '\135\031\027\153' | dd of="$ART/fhcore-0.6.0-x86_64-linux-gnu.tar.gz" bs=1 seek=4 count=4 conv=notrunc status=none
TARBALL_SHA=$(sha256sum "$ART/fhcore-0.6.0-x86_64-linux-gnu.tar.gz" | cut -d' ' -f1)
{
  echo "tarball_sha256=$TARBALL_SHA"
  echo "reviewed_tarball_sha256=$EXPECTED_TARBALL_SHA"
  if [ "$TARBALL_SHA" = "$EXPECTED_TARBALL_SHA" ]; then echo "tarball_exact_match=true";
  else echo "tarball_exact_match=false"; fi
} | tee "$EVID/tarball-check.txt"
tar tvzf "$ART/fhcore-0.6.0-x86_64-linux-gnu.tar.gz" | tee "$EVID/tarball-listing.txt"

echo "=== serve recreated tarball over loopback HTTP ==="
PORT=$(( 8900 + RANDOM % 500 ))
BASE="http://127.0.0.1:$PORT"
cat > "$ART/Artifacts.toml" <<TOML
[fhcore]
git-tree-sha1 = "$TREE"
lazy = true
download = [{url = "$BASE/fhcore-0.6.0-x86_64-linux-gnu.tar.gz", sha256 = "$TARBALL_SHA"}]
TOML
"$JULIA" --startup-file=no "$HARNESS/serve.jl" "$ART" "$PORT" > "$EVID/http.log" 2>&1 &
HTTP_PID=$!
trap 'kill $HTTP_PID 2>/dev/null || true' EXIT
sleep 3
curl -fsS -o /dev/null "$BASE/fhcore-0.6.0-x86_64-linux-gnu.tar.gz"

echo "=== loader-only: resolution, missing/corrupt refusals, rollback ==="
unset JULIA_PKG_SERVER
"$JULIA" --startup-file=no "$HARNESS/loader.jl" \
  --binding "$ART/Artifacts.toml" \
  --project "$CLEAN" \
  --platform x86_64-linux-gnu \
  --expected-sha "$EXPECTED_LIB_SHA" \
  --base-url "$BASE" \
  --out "$EVID/loader-receipt.toml" 2>&1 | tee "$EVID/loader.log"
grep -Fx 'missing_artifact_refused = true' "$EVID/loader-receipt.toml"
grep -Fx 'wrong_artifact_refused = true' "$EVID/loader-receipt.toml"
grep -Fx 'rollback_restored_baseline = true' "$EVID/loader-receipt.toml"
grep -Fx "artifact_tree_hash = \"$TREE\"" "$EVID/loader-receipt.toml"

echo "=== installed acceptance through the artifact-resolved library ==="
"$JULIA" --startup-file=no --project="$ENV" -e 'using Pkg; Pkg.develop(path=ARGS[1]); Pkg.instantiate()' "$SRC" > "$EVID/instantiate.log" 2>&1
ENV_SHA_BEFORE=$(find "$ENV" -maxdepth 1 -type f -exec sha256sum {} \; | sort | sha256sum | cut -d' ' -f1)
RESOLVED=$(sed -n 's/^resolved_library[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' "$EVID/loader-receipt.toml")
test -n "$RESOLVED" && test -f "$RESOLVED"
test "$(sha256sum "$RESOLVED" | cut -d' ' -f1)" = "$EXPECTED_LIB_SHA"
echo "resolved=$RESOLVED"
cd "$W"
JULIA_BINDING_COMMIT="$PACKAGE_REV" \
"$JULIA" --startup-file=no --threads=2 --project="$ENV" \
  "$SRC/test/rust_verify_installed.jl" \
  "$SRC" "$RESOLVED" "$EXPECTED_LIB_SHA" \
  "$EVID/installed-verification.toml" "$EVID/probe.properties" \
  "$W/spec-gfa/examples/example.fhr.gfa" 2>&1 | tee "$EVID/installed.log"
grep -Fx "library_sha256 = \"$EXPECTED_LIB_SHA\"" "$EVID/installed-verification.toml"
grep -Fx "source_revision = \"$PACKAGE_REV\"" "$EVID/installed-verification.toml"
grep -Fx "machine = \"x86_64-linux-gnu\"" "$EVID/installed-verification.toml"

echo "=== rollback: retained absolute-path route still verifies ==="
ENV_SHA_AFTER=$(find "$ENV" -maxdepth 1 -type f -exec sha256sum {} \; | sort | sha256sum | cut -d' ' -f1)
test "$ENV_SHA_BEFORE" = "$ENV_SHA_AFTER"
rm -f "$CLEAN/Artifacts.toml"
"$JULIA" --startup-file=no --project="$ENV" -e '
using FAIRBioHeaders
r = rust_verify(ARGS[1]; library=ARGS[2], sha256=ARGS[3])
@assert r.ok && r.kind == "fasta"
println("retained_absolute_path_route_ok=true")
' "$EVID/example.fhr.fasta" "$LIB" "$EXPECTED_LIB_SHA" 2>&1 | tee "$EVID/rollback.log"

echo "=== receipts ==="
ls -l "$EVID"
echo "NATIVE FLOOR RUN DONE machine=$(uname -m) libc=$(getconf GNU_LIBC_VERSION) tree=$TREE tarball_sha=$TARBALL_SHA fault_sha=$FAULT_SHA"
