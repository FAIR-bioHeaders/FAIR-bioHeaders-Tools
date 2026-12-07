#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Build the Wasm release artifacts from one built module (specs/017-wasm-core,
# T014). Publishes nothing.
#
#   packaging/build.sh MODULE OUTDIR [--release]
#
# MODULE is a release build of fhcore_wasm.wasm (cargo build --target
# wasm32-wasip1 --release --locked, with the --remap-path-prefix flags of
# .github/workflows/wasm.yml). OUTDIR receives, for the crate's version X.Y.Z:
#
#   fhcore-X.Y.Z.wasm                         the module
#   fair-bioheaders-core-X.Y.Z.tgz            the npm package @fair-bioheaders/core
#   fair-bioheaders-core-wasm-V.jar           the Maven artifact
#   fair-bioheaders-core-wasm-V-sources.jar   io.github.fair-bioheaders:fair-bioheaders-core-wasm
#   fair-bioheaders-core-wasm-V-javadoc.jar
#   fair-bioheaders-core-wasm-V.pom           its consumer pom (flattened)
#
# V is java/pom.xml's version (X.Y.Z-SNAPSHOT between releases); --release
# builds V = X.Y.Z (release.yml). Both packages carry the module, LICENSE, the
# Wasm workspace's third-party notices, the licence-text supplement they were
# generated with and the CPython licence. Check the result with
# `python3 release/engine_release.py check-wasm OUTDIR --version X.Y.Z`.
# Needs node/npm, a JDK 17+ and Maven 3.9+.
set -euo pipefail

module=${1:?usage: build.sh MODULE OUTDIR [--release]}
out=${2:?usage: build.sh MODULE OUTDIR [--release]}
release=${3:-}
[ -z "$release" ] || [ "$release" = --release ] || { echo "build.sh: unknown option $release" >&2; exit 2; }
crate=$(cd "$(dirname "$0")/.." && pwd)
root=$(cd "$crate/../.." && pwd)
module=$(cd "$(dirname "$module")" && pwd)/$(basename "$module")
[ -f "$module" ] || { echo "build.sh: no module at $module" >&2; exit 1; }
mkdir -p "$out"
out=$(cd "$out" && pwd)
version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' "$crate/Cargo.toml" | head -n 1)
[ -n "$version" ] || { echo "build.sh: no version in $crate/Cargo.toml" >&2; exit 1; }
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fhcore-packages.XXXXXX")
trap 'rm -rf "$work"' EXIT

licences=(
  "$root/LICENSE"
  "$crate/THIRD-PARTY-LICENSES.yaml"
  "$root/crates/fair-bioheaders-tools-python/THIRD-PARTY-LICENSES-SUPPLEMENT.json"
  "$root/crates/fair-bioheaders-tools/licenses/CPYTHON-3.13.16-LICENSE.txt"
)

# The module.
cp "$module" "$out/fhcore-$version.wasm"

# npm: the host, its types, the module beside it (FhCore.load() with no
# argument reads ./fhcore.wasm), the README and the licence files. The
# package.json is js/package.json without "private" and with every shipped
# file listed.
npm_stage="$work/npm"
mkdir -p "$npm_stage"
cp "$crate/js/index.js" "$crate/js/index.d.ts" "$npm_stage/"
cp "$module" "$npm_stage/fhcore.wasm"
cp "$crate/packaging/README.npm.md" "$npm_stage/README.md"
cp "${licences[@]}" "$npm_stage/"
node - "$crate/js/package.json" "$npm_stage/package.json" "$version" <<'NODE'
const fs = require("node:fs");
const [src, dest, version] = process.argv.slice(2);
const pkg = JSON.parse(fs.readFileSync(src, "utf8"));
if (pkg.version !== version) throw new Error(`js/package.json is ${pkg.version}, the crate ${version}`);
delete pkg.private;
delete pkg.scripts;
pkg.files = ["index.js", "index.d.ts", "fhcore.wasm", "LICENSE", "THIRD-PARTY-LICENSES.yaml",
  "THIRD-PARTY-LICENSES-SUPPLEMENT.json", "CPYTHON-3.13.16-LICENSE.txt"];
pkg.publishConfig = { access: "public" };
fs.writeFileSync(dest, JSON.stringify(pkg, null, 2) + "\n");
NODE
(cd "$npm_stage" && npm pack --pack-destination "$out" --loglevel warn)

# Maven: build a copy of java/ (so --release can set the version without
# touching the checkout), with the module and the licence files from this
# checkout. Tests are run by wasm.yml's chicory jobs on the same module; here
# only the artifacts are built, and packaging/Smoke.java runs the jar.
java_stage="$work/java"
cp -R "$crate/java" "$java_stage"
rm -rf "$java_stage/target"
if [ -n "$release" ]; then
  python3 - "$java_stage/pom.xml" "$version" <<'PY'
import re, sys
path, version = sys.argv[1], sys.argv[2]
text = open(path, encoding="utf-8").read()
# The project's own <version>, the first after its <artifactId>.
new, n = re.subn(
    r"(<artifactId>fair-bioheaders-core-wasm</artifactId>\s*<version>)[^<]+(</version>)",
    rf"\g<1>{version}\g<2>", text, count=1)
if n != 1:
    sys.exit("build.sh: cannot set the version in pom.xml")
open(path, "w", encoding="utf-8").write(new)
PY
fi
(cd "$java_stage" && mvn -B -ntp -q package -DskipTests \
  -Dfhcore.wasm="$module" -Dfhcore.repo="$root")
jv=$(sed -n 's/^version=//p' "$java_stage/target/maven-archiver/pom.properties")
[ -n "$jv" ] || { echo "build.sh: no version in the built jar's pom.properties" >&2; exit 1; }
for suffix in "" -sources -javadoc; do
  cp "$java_stage/target/fair-bioheaders-core-wasm-$jv$suffix.jar" "$out/"
done
# The consumer pom (flatten-maven-plugin): no build section, no test dependencies.
cp "$java_stage/target/.flattened-pom.xml" "$out/fair-bioheaders-core-wasm-$jv.pom"
ls -l "$out"
