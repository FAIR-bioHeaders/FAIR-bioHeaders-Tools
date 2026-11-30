#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Release checks for the engine distribution fair-bioheaders-tools (specs/007).

Commands:
  preflight --tag core-vX.Y.Z [--notes PATH]
      The tag is core-vMAJOR.MINOR.PATCH, a final release equal to the workspace
      version and the bundles dependency version, with a "## X.Y.Z" entry in
      crates/CHANGELOG.md (written to --notes). Prints "version=X.Y.Z".
  version
      Prints the workspace version as a Python (PEP 440) version.
  check-dist DIR --version V
      DIR holds exactly the seven release wheels and one sdist of
      fair-bioheaders-tools V, and nothing else; each wheel's METADATA names
      that distribution and version.
  sums DIR [--verify]
      Writes DIR/SHA256SUMS over the release files, or verifies DIR against it.

Standard library only (Python 3.9+).

Exit status: 0 success, 1 a failed check, 2 usage error.
"""

import argparse
import hashlib
import re
import subprocess
import sys
import zipfile
from pathlib import Path

try:
    import tomllib
except ModuleNotFoundError:  # Python < 3.11: the toolkit's test matrix includes 3.9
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


def check_dist(directory, version):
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
    for name in sorted(set(present) & set(expected)):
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
    p = sub.add_parser("sums")
    p.add_argument("directory", type=Path)
    p.add_argument("--verify", action="store_true")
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
            for name in check_dist(args.directory, args.version):
                print(name)
        elif args.command == "sums":
            names = (
                verify_sums(args.directory)
                if args.verify
                else write_sums(args.directory)
            )
            for name in names:
                print(name)
    except CheckError as error:
        print(f"engine_release.py {args.command}: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
