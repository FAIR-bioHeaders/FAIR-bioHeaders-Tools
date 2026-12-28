#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Check the retained toolkit metadata and the Rust citation (Python 3.11+)."""

import argparse
import ast
import datetime
import json
import re
import sys
import tomllib
from pathlib import Path
from xml.etree import ElementTree


def check(root: Path, tag: str | None = None) -> list[str]:
    project = tomllib.loads((root / "pyproject.toml").read_text())["tool"]["poetry"]
    version = project["version"]
    problems = []
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        problems.append("package version must be a stable X.Y.Z release")
    if tag is not None and tag != "v" + version:
        problems.append(f"tag {tag!r} does not match package {version!r}")
    compat = tomllib.loads((root / "compat/fhr/pyproject.toml").read_text())["project"]
    if (compat["version"], compat["dependencies"]) != (
        version,
        [f"fair-bioheaders=={version}"],
    ):
        problems.append("compat/fhr version and sole exact dependency must match")
    tree = ast.parse((root / "bioheaders/__init__.py").read_text())
    code_versions = [
        ast.literal_eval(node.value)
        for node in tree.body
        if isinstance(node, ast.Assign)
        and any(
            isinstance(target, ast.Name) and target.id == "__version__"
            for target in node.targets
        )
    ]
    if code_versions != [version]:
        problems.append("bioheaders.__version__ must match package")
    # Decision 29 (Tools#206): the Galaxy wrappers' @TOOL_VERSION@ is not a
    # release-version holder of this package — the wrappers stay in Tools and
    # pin the PUBLISHED toolkit; galaxy-tools.yml fails closed unless
    # @TOOL_VERSION@ equals that verified pin. Mirrors the Tools-Python copy.
    macros = ElementTree.parse(root / "galaxy/tools/fair_bioheaders/macros.xml")
    suffixes = [
        node.text for node in macros.findall("./token[@name='@VERSION_SUFFIX@']")
    ]
    if len(suffixes) != 1 or not re.fullmatch(r"[0-9]+", suffixes[0] or ""):
        problems.append("Galaxy @VERSION_SUFFIX@ must be one nonnegative integer")
    plugin = json.loads(
        (root / "plugins/fair-bioheaders/.claude-plugin/plugin.json").read_text()
    )
    if plugin["version"] != version:
        problems.append("plugin version must match package")
    # Specification #299: the Tools citation follows the Rust tag. The
    # retained toolkit and its optional vX.Y.Z tag stay independent.
    engine = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]["package"]
    citation = (root / "CITATION.cff").read_text()

    # CI runs before dependencies are installed. Require single-line,
    # top-level scalars, excluding nested keys in preferred-citation.
    def scalar(key: str) -> str | None:
        lines = re.findall(rf"^{key}:(.*)$", citation, re.M)
        if len(lines) != 1:
            return None
        # A comment starts after whitespace outside the scalar. None of
        # these fields allows embedded quotes or a literal hash.
        match = re.fullmatch(
            r"""[ \t]+(['"]?)([^'"#]+?)\1(?:[ \t]+#.*)?[ \t]*""", lines[0]
        )
        return match[2] if match else None

    for key, expected in {
        "title": "FAIR-bioHeaders Tools",
        "doi": "10.5281/zenodo.6762547",
        "version": f"core-v{engine['version']}",
    }.items():
        if scalar(key) != expected:
            problems.append(f"CITATION.cff {key} must be {expected}")
    date = scalar("date-released")
    if date is None or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date):
        problems.append("CITATION.cff requires one explicit release date")
    else:
        try:
            datetime.date.fromisoformat(date)
        except ValueError:
            problems.append("CITATION.cff release date is not a calendar date")
    readme = re.search(
        r"^\*\*([0-9]+\.[0-9]+\.[0-9]+)\*\*", (root / "README.md").read_text(), re.M
    )
    if not readme or readme.group(1) != version:
        problems.append("README current version must match package")
    if not re.search(
        r"^## " + re.escape(version) + r" \(", (root / "CHANGELOG.md").read_text(), re.M
    ):
        problems.append("CHANGELOG requires the release version heading")
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[1]
    )
    parser.add_argument("--tag", help="also require this exact toolkit vX.Y.Z tag")
    args = parser.parse_args()
    try:
        problems = check(args.root, args.tag)
    except (
        OSError,
        ValueError,
        KeyError,
        SyntaxError,
        ElementTree.ParseError,
    ) as error:
        problems = [str(error)]
    if problems:
        print("release versions: " + "; ".join(problems), file=sys.stderr)
        return 1
    print("release versions: toolkit metadata and Rust citation checks passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
