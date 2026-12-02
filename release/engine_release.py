#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Release checks for the engine distribution fair-bioheaders-tools (specs/007).

Commands:
  preflight --tag core-vX.Y.Z [--notes PATH]
      The tag is core-vMAJOR.MINOR.PATCH, a final release equal to the workspace
      version and the bundles dependency version, with a "## X.Y.Z" entry in
      crates/CHANGELOG.md (written to --notes), and no toolkit ABI transition
      pending (TOOLKIT_ABI_TRANSITION empty in engine-python.yml). Prints
      "version=X.Y.Z".
  version
      Prints the workspace version as a Python (PEP 440) version.
  check-dist DIR --version V [--recovery]
      DIR holds exactly the seven release wheels and one sdist of
      fair-bioheaders-tools V, and nothing else; each wheel's METADATA names
      that distribution and version; every wheel and the sdist carry
      LICENSE, THIRD-PARTY-LICENSES.yaml, THIRD-PARTY-LICENSES-SUPPLEMENT.json and
      CPYTHON-3.13.16-LICENSE.txt, and no notices hold a NOT FOUND licence text.
      With --recovery (re-publishing an existing tag), the supplement and the
      CPython licence are each required only if the release's files carry it:
      releases cut before Tools#237 (core-v0.1.0) need only LICENSE and the
      notices, and releases cut before engine 0.3.0 no CPython licence.
  notices --generated JSON [--supplement JSON] [--notices YAML]
      JSON is `cargo bundle-licenses --format json` output without --previous.
      Every crate licence it records as NOT FOUND has an entry (same name,
      version, licence expression and licence) in the supplement, with a text
      and its source URLs; the supplement has no stale entries; the committed
      notices hold no NOT FOUND text (Tools#237).
  sums DIR [--verify]
      Writes DIR/SHA256SUMS over the release files, or verifies DIR against it.

Standard library only (Python 3.9+).

Exit status: 0 success, 1 a failed check, 2 usage error.
"""

import argparse
import hashlib
import json
import re
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11 (3.10 is still supported)
    tomllib = None

ROOT = Path(__file__).resolve().parents[1]
DIST_NAME = "fair-bioheaders-tools"
FILE_STEM = "fair_bioheaders_tools"
TAG_RE = re.compile(r"^core-v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
FINAL_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")
#: Wheel platform tags of a release (Tools#210 tiers 1 and 2; research R2).
PLATFORMS = (
    "manylinux_2_28_x86_64",
    "manylinux_2_28_aarch64",
    "musllinux_1_2_x86_64",
    "musllinux_1_2_aarch64",
    "macosx_11_0_arm64",
    "macosx_10_12_x86_64",
    "win_amd64",
)
SUMS = "SHA256SUMS"
CRATE = ROOT / "crates" / "fair-bioheaders-tools-python"
NOTICES = "THIRD-PARTY-LICENSES.yaml"
SUPPLEMENT = "THIRD-PARTY-LICENSES-SUPPLEMENT.json"
#: The PSF License of the CPython 3.13.16 data in html_entities.rs (engine 0.3.0).
CPYTHON_LICENSE = "CPYTHON-3.13.16-LICENSE.txt"
#: Licence files every wheel (in .dist-info/licenses/) and the sdist carry.
LICENSE_FILES = ("LICENSE", NOTICES, SUPPLEMENT, CPYTHON_LICENSE)
#: Licence files added after the first release: --recovery requires each only
#: when the release's files carry it (the rule that release was built under).
LATER_LICENSE_FILES = (SUPPLEMENT, CPYTHON_LICENSE)
#: cargo-bundle-licenses 5.0.0 writes this when a crate ships no licence text.
NOT_FOUND = "NOT FOUND"
#: A licence text whose scalar value is NOT FOUND: plain or quoted, on the
#: key's line or folded onto the next (YAML or JSON).
NOT_FOUND_RE = re.compile(
    r"""(?m)^[ \t]*(?:-[ \t]+)?(["']?)text\1[ \t]*:[ \t]*(?:\r?\n[ \t]+)?"""
    r"""(["']?)NOT FOUND\2[ \t]*,?[ \t]*\r?$"""
)


class CheckError(Exception):
    """A release check failed."""


def workspace_versions(root=ROOT):
    """(workspace version, bundles dependency version) from Cargo.toml."""
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    if tomllib is not None:
        workspace = tomllib.loads(text)["workspace"]
        version = workspace["package"]["version"]
        bundles = workspace["dependencies"]["fair-bioheaders-tools-bundles"].get(
            "version"
        )
        return version, bundles
    # Minimal reader for Python < 3.11, limited to the two lines this needs.
    package = re.search(r'(?ms)^\[workspace\.package\]$.*?^version = "([^"]+)"', text)
    bundles = re.search(
        r'(?m)^fair-bioheaders-tools-bundles = \{[^}]*\bversion = "([^"]+)"', text
    )
    if not package:
        raise CheckError("Cargo.toml has no [workspace.package] version")
    return package.group(1), bundles.group(1) if bundles else None


def pep440(cargo_version):
    """Map a Cargo version to the Python version maturin gives the package."""
    match = re.fullmatch(r"(\d+\.\d+\.\d+)(?:-([A-Za-z]+)\.?(\d+)?)?", cargo_version)
    if not match:
        raise CheckError(f"unsupported Cargo version {cargo_version!r}")
    base, label, number = match.groups()
    if label is None:
        return base
    label = label.lower()
    kinds = {"dev": ".dev", "alpha": "a", "a": "a", "beta": "b", "b": "b", "rc": "rc"}
    if label not in kinds:
        raise CheckError(f"unsupported pre-release label in {cargo_version!r}")
    return f"{base}{kinds[label]}{number or 0}"


def changelog_entry(version, root=ROOT):
    """The text under "## <version>" in crates/CHANGELOG.md."""
    path = root / "crates" / "CHANGELOG.md"
    if not path.is_file():
        raise CheckError(f"{path.relative_to(root)} is missing")
    lines = path.read_text(encoding="utf-8").splitlines()
    heading = re.compile(rf"^## {re.escape(version)}(\s|$)")
    out, found = [], False
    for line in lines:
        if found and line.startswith("## "):
            break
        if found:
            out.append(line)
        elif heading.match(line):
            found = True
    text = "\n".join(out).strip()
    if not found or not text:
        raise CheckError(f"crates/CHANGELOG.md has no '## {version}' entry")
    return text + "\n"


#: engine-python.yml's toolkit ABI transition marker (ENGINE-RELEASE.md,
#: "Changing the ABI"): one line, empty outside an ABI change.
TRANSITION_RE = re.compile(r"(?m)^\s*TOOLKIT_ABI_TRANSITION:[ \t]*(.*?)[ \t]*$")


def toolkit_transition(root=ROOT):
    """Refuse a release while engine-python.yml marks a toolkit ABI transition:
    the toolkit suite has not run against this engine (Tools#214)."""
    path = root / ".github" / "workflows" / "engine-python.yml"
    if not path.is_file():
        return
    found = TRANSITION_RE.findall(path.read_text(encoding="utf-8"))
    if len(found) != 1:
        raise CheckError(
            f"{path.relative_to(root)} must set TOOLKIT_ABI_TRANSITION exactly once "
            f"(found {len(found)})"
        )
    value = found[0].split("#", 1)[0].strip()
    if value not in ("''", '""', ""):
        raise CheckError(
            f"TOOLKIT_ABI_TRANSITION is {value} in {path.relative_to(root)}: move "
            "TOOLKIT_COMMIT to a Tools-Python commit that requires the new ABI and "
            "clear it before tagging (release/ENGINE-RELEASE.md, Changing the ABI)"
        )


def preflight(tag, root=ROOT):
    match = TAG_RE.match(tag)
    if not match:
        raise CheckError(f"tag {tag!r} is not core-vMAJOR.MINOR.PATCH")
    version = tag[len("core-v") :]
    workspace, bundles = workspace_versions(root)
    if not FINAL_RE.match(workspace):
        raise CheckError(f"workspace version {workspace!r} is not a final release")
    if workspace != version:
        raise CheckError(f"tag {tag} does not match workspace version {workspace}")
    if bundles != workspace:
        raise CheckError(
            f"bundles dependency version {bundles!r} differs from workspace version {workspace}"
        )
    toolkit_transition(root)
    return version, changelog_entry(version, root)


def expected_files(version):
    wheels = [f"{FILE_STEM}-{version}-cp39-abi3-{p}.whl" for p in PLATFORMS]
    return sorted(wheels + [f"{FILE_STEM}-{version}.tar.gz"])


def wheel_metadata(path):
    with zipfile.ZipFile(path) as wheel:
        names = [n for n in wheel.namelist() if n.endswith(".dist-info/METADATA")]
        if len(names) != 1:
            raise CheckError(f"{path.name}: expected one METADATA, found {len(names)}")
        text = wheel.read(names[0]).decode("utf-8")
    fields = {}
    for line in text.splitlines():
        if not line.strip():
            break
        key, _, value = line.partition(":")
        fields.setdefault(key.strip(), value.strip())
    return fields


def artifact_licences(path):
    """(licence files present, notices text or None) of a wheel or sdist.

    Wheels carry them in .dist-info/licenses/, the sdist at its top level.
    """
    present, notices = set(), None
    if path.name.endswith(".whl"):
        with zipfile.ZipFile(path) as wheel:
            for name in wheel.namelist():
                for licence in LICENSE_FILES:
                    if name.endswith(f".dist-info/licenses/{licence}"):
                        present.add(licence)
                        if licence == NOTICES:
                            notices = wheel.read(name).decode("utf-8")
    else:
        with tarfile.open(path) as sdist:
            for member in sdist.getmembers():
                parts = member.name.split("/")
                if len(parts) == 2 and parts[1] in LICENSE_FILES and member.isfile():
                    present.add(parts[1])
                    if parts[1] == NOTICES:
                        notices = sdist.extractfile(member).read().decode("utf-8")
    return present, notices


def licence_problems(name, present, notices, required=LICENSE_FILES):
    """Licence files missing from one artifact, or notices with NOT FOUND texts.

    REQUIRED is LICENSE_FILES except in recovery of an older release. Without
    the supplement (releases cut before Tools#237, core-v0.1.0) the notices
    may hold NOT FOUND texts.
    """
    where = "no .dist-info/licenses/" if name.endswith(".whl") else "no top-level "
    complete = SUPPLEMENT in required
    problems = [f"{name}: {where}{f}" for f in required if f not in present]
    if complete and notices is not None and NOT_FOUND_RE.search(notices):
        problems.append(f"{name}: {NOTICES} has NOT FOUND licence texts")
    return problems


def refuse_tracked(directory):
    """Fail if DIRECTORY holds files tracked by git.

    Release artifacts must be staged in a directory of their own: a tracked
    directory (such as this repository's release/ tooling) mixes source files
    into the artifact set (review finding on Tools#233). Outside a git work
    tree, or without git, there is nothing to check.
    """
    try:
        result = subprocess.run(
            ["git", "-C", str(directory), "ls-files", "--", "."],
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError:
        return
    tracked = sorted(Path(line).name for line in result.stdout.splitlines() if line)
    if result.returncode == 0 and tracked:
        raise CheckError(
            f"{directory} holds files tracked by git ({', '.join(tracked)}); "
            "stage release artifacts in an untracked directory such as $RUNNER_TEMP/release-dist"
        )


def check_dist(directory, version, recovery=False):
    """Check a release's distribution files.

    RECOVERY (pypi-recovery on an existing tag) requires each later licence
    file (LATER_LICENSE_FILES) only when the release's files carry it, so
    releases cut before it are checked against the rule they were built under:
    the complete-notices rule (Tools#237: the supplement in every artifact, no
    NOT FOUND text) and the CPython licence (engine 0.3.0). A file some
    artifacts carry is required in all of them.
    """
    directory = Path(directory)
    refuse_tracked(directory)
    present = sorted(p.name for p in directory.iterdir() if p.is_file())
    expected = expected_files(version)
    problems = []
    extra = sorted(set(present) - set(expected))
    missing = sorted(set(expected) - set(present))
    if extra:
        problems.append("unexpected files: " + ", ".join(extra))
    if missing:
        problems.append("missing files: " + ", ".join(missing))
    artifacts = sorted(set(present) & set(expected))
    licences = {name: artifact_licences(directory / name) for name in artifacts}
    required = tuple(
        licence
        for licence in LICENSE_FILES
        if not recovery
        or licence not in LATER_LICENSE_FILES
        or any(licence in found for found, _ in licences.values())
    )
    for name in artifacts:
        problems.extend(licence_problems(name, *licences[name], required=required))
        if not name.endswith(".whl"):
            continue
        fields = wheel_metadata(directory / name)
        if fields.get("Name") != DIST_NAME or fields.get("Version") != version:
            problems.append(
                f"{name}: METADATA says {fields.get('Name')} {fields.get('Version')}"
            )
    if problems:
        raise CheckError("; ".join(problems))
    return expected


def check_notices(generated, supplement, notices_text=None):
    """Check the licence-text supplement against the generated notices.

    GENERATED and SUPPLEMENT are cargo-bundle-licenses bundles (dicts): the
    tool's own output without --previous, and the hand-maintained supplement
    passed to it as --previous. Returns the (name, version) keys supplemented.
    """

    def libraries(bundle, what):
        libs = bundle.get("third_party_libraries")
        if not isinstance(libs, list):
            raise CheckError(f"{what} has no third_party_libraries list")
        return libs

    problems = []
    if supplement.get("root_name") != generated.get("root_name"):
        problems.append(
            f"supplement root_name {supplement.get('root_name')!r} is not "
            f"{generated.get('root_name')!r}"
        )
    missing = {}
    for lib in libraries(generated, "generated notices"):
        absent = [x["license"] for x in lib["licenses"] if x.get("text") == NOT_FOUND]
        if absent:
            missing[(lib["package_name"], lib["package_version"])] = (lib, absent)
    entries = {}
    for entry in libraries(supplement, "supplement"):
        key = (entry.get("package_name"), entry.get("package_version"))
        if key in entries:
            problems.append(f"supplement lists {key[0]} {key[1]} twice")
        entries[key] = entry
    for key, (lib, absent) in sorted(missing.items()):
        label = f"{key[0]} {key[1]}"
        entry = entries.get(key)
        if entry is None:
            problems.append(f"{label}: NOT FOUND licence text has no supplement entry")
            continue
        if entry.get("license") != lib["license"]:
            problems.append(
                f"{label}: supplement licence {entry.get('license')!r} is not "
                f"{lib['license']!r}"
            )
        texts = {}
        for item in entry.get("licenses") or []:
            licence = item.get("license")
            if licence in texts:
                problems.append(f"{label}: supplement lists licence {licence} twice")
            texts[licence] = item
        for licence in absent:
            item = texts.pop(licence, None)
            if item is None:
                problems.append(f"{label}: no supplement text for {licence}")
                continue
            text = item.get("text")
            if not isinstance(text, str) or not text.strip() or text == NOT_FOUND:
                problems.append(f"{label}: empty supplement text for {licence}")
            sources = item.get("text_sources")
            if (
                not isinstance(sources, list)
                or not sources
                or not all(
                    isinstance(u, str) and u.startswith("https://") for u in sources
                )
            ):
                problems.append(f"{label}: {licence} needs https text_sources")
        for licence in sorted(texts, key=str):
            problems.append(f"{label}: stale supplement text for {licence}")
    for key in sorted(set(entries) - set(missing), key=str):
        problems.append(f"stale supplement entry {key[0]} {key[1]}")
    if notices_text is not None and NOT_FOUND_RE.search(notices_text):
        problems.append(
            f"{NOTICES} still has NOT FOUND licence texts; regenerate it with "
            f"--previous {SUPPLEMENT}"
        )
    if problems:
        raise CheckError("; ".join(problems))
    return sorted(missing)


def load_json(path):
    try:
        return json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise CheckError(f"cannot read {path}: {error}") from error


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def write_sums(directory):
    directory = Path(directory)
    refuse_tracked(directory)
    files = sorted(
        p.name for p in directory.iterdir() if p.is_file() and p.name != SUMS
    )
    text = "".join(f"{sha256(directory / name)}  {name}\n" for name in files)
    (directory / SUMS).write_text(text, encoding="utf-8")
    return files


def verify_sums(directory):
    directory = Path(directory)
    refuse_tracked(directory)
    listed = {}
    for line in (directory / SUMS).read_text(encoding="utf-8").splitlines():
        digest, sep, name = line.partition("  ")
        if not sep or not re.fullmatch(r"[0-9a-f]{64}", digest) or "/" in name:
            raise CheckError(f"malformed {SUMS} line: {line!r}")
        listed[name] = digest
    problems = []
    for name, digest in sorted(listed.items()):
        path = directory / name
        if not path.is_file():
            problems.append(f"{name} is listed but absent")
        elif sha256(path) != digest:
            problems.append(f"{name} does not match {SUMS}")
    unlisted = sorted(
        p.name
        for p in directory.iterdir()
        if p.is_file() and p.name not in listed and p.name != SUMS
    )
    if unlisted:
        problems.append("files not in SHA256SUMS: " + ", ".join(unlisted))
    if problems:
        raise CheckError("; ".join(problems))
    return sorted(listed)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("preflight")
    p.add_argument("--tag", required=True)
    p.add_argument("--notes", type=Path)
    sub.add_parser("version")
    p = sub.add_parser("check-dist")
    p.add_argument("directory", type=Path)
    p.add_argument("--version", required=True)
    p.add_argument("--recovery", action="store_true")
    p = sub.add_parser("sums")
    p.add_argument("directory", type=Path)
    p.add_argument("--verify", action="store_true")
    p = sub.add_parser("notices")
    p.add_argument("--generated", type=Path, required=True)
    p.add_argument("--supplement", type=Path, default=CRATE / SUPPLEMENT)
    p.add_argument("--notices", type=Path, default=CRATE / NOTICES)
    args = parser.parse_args(argv)
    try:
        if args.command == "preflight":
            version, notes = preflight(args.tag)
            if args.notes:
                args.notes.write_text(notes, encoding="utf-8")
            print(f"version={version}")
        elif args.command == "version":
            print(pep440(workspace_versions()[0]))
        elif args.command == "check-dist":
            for name in check_dist(args.directory, args.version, args.recovery):
                print(name)
        elif args.command == "sums":
            names = (
                verify_sums(args.directory)
                if args.verify
                else write_sums(args.directory)
            )
            for name in names:
                print(name)
        elif args.command == "notices":
            try:
                notices_text = args.notices.read_text(encoding="utf-8")
            except OSError as error:
                raise CheckError(f"cannot read {args.notices}: {error}") from error
            keys = check_notices(
                load_json(args.generated), load_json(args.supplement), notices_text
            )
            print(f"{len(keys)} crates supplemented")
    except CheckError as error:
        print(f"engine_release.py {args.command}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
