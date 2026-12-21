# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Flag pull requests that change Python-toolkit paths now owned by
FAIR-bioHeaders-Tools-Python (Tools#205/#206).

Adding or modifying an "owned" path is an error; a "transition" path (a Python
workflow that still runs here until the D6 step 5 cleanup) is a warning.
Deleting either is not blocked, because removing them is the gated cleanup
step, but it is reported as a warning so reviewers confirm it is that step.
With --allow (the maintainer-applied ``python-path-exception`` label) errors are
reported as warnings and the check passes.

usage: check_python_owned_paths.py --rules FILE --base SHA --head SHA [--allow]
       check_python_owned_paths.py --rules FILE --self-test
Standard library only; reads git through subprocess, never the network.
"""

import argparse
import fnmatch
import os
import subprocess
import sys

TOOLS_PYTHON = "https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python"
KINDS = ("owned", "transition", "exempt")


def load_rules(path):
    rules = []
    with open(path, encoding="utf-8") as handle:
        for number, raw in enumerate(handle, 1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            kind, _, pattern = line.partition(" ")
            pattern = pattern.strip()
            if kind not in KINDS or not pattern or " " in pattern:
                raise SystemExit(f"{path}:{number}: bad rule {line!r}")
            rules.append((kind, pattern))
    return rules


def matches(pattern, path):
    if pattern.endswith("/"):
        return path.startswith(pattern)
    if "*" in pattern:
        return fnmatch.fnmatchcase(path, pattern)
    return path == pattern


def classify(rules, path):
    """None if any exempt rule matches, else the first owned/transition match,
    else None."""
    if any(kind == "exempt" and matches(p, path) for kind, p in rules):
        return None
    for kind, pattern in rules:
        if kind != "exempt" and matches(pattern, path):
            return kind
    return None


def changed(base, head):
    out = subprocess.run(
        ["git", "diff", "--name-status", "--no-renames", "-z", f"{base}...{head}"],
        check=True,
        capture_output=True,
    ).stdout.decode("utf-8", "surrogateescape")
    fields = out.split("\0")
    return [(fields[i][:1], fields[i + 1]) for i in range(0, len(fields) - 1, 2)]


def evaluate(rules, pairs, allow):
    """Split changed paths into errors, warnings and deletions. Warnings are
    (path, kind) pairs so the message can say why."""
    errors, warnings, deletions = [], [], []
    for status, path in pairs:
        kind = classify(rules, path)
        if kind is None:
            continue
        if status == "D":
            deletions.append(path)
        elif kind == "owned" and not allow:
            errors.append(path)
        else:
            warnings.append((path, kind))
    return errors, warnings, deletions


def escape(text):
    """Workflow-command message data."""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def escape_property(text):
    """Workflow-command property values (file=...) also escape ':' and ','."""
    return escape(text).replace(":", "%3A").replace(",", "%2C")


def code(text):
    """A path as Markdown inline code that a backtick or newline cannot break."""
    text = text.replace("\r", "\\r").replace("\n", "\\n")
    return f"`` {text} ``" if "`" in text else f"`{text}`"


def report(errors, warnings, deletions):
    where = f"{TOOLS_PYTHON} (see its CONTRIBUTING.md)"
    for path in errors:
        print(
            f"::error file={escape_property(path)}::{escape(path)} is owned by "
            f"FAIR-bioHeaders-Tools-Python since 0.14.0; make this change there: {where}"
        )
    for path, kind in warnings:
        why = (
            "owned by Tools-Python; allowed here by the python-path-exception label"
            if kind == "owned"
            else "a Python workflow that runs here only until the Tools#206 cleanup"
        )
        print(f"::warning file={escape_property(path)}::{escape(path)}: {why}")
    for path in deletions:
        print(
            f"::warning file={escape_property(path)}::{escape(path)}: deleted; "
            "allowed only as the gated Tools#206 D6 step 5 cleanup"
        )
    lines = ["## Python toolkit paths (Tools-Python owns these)", ""]
    if not (errors or warnings or deletions):
        lines.append("No Python-toolkit paths changed.")
    for title, items in (
        ("Errors: change these in FAIR-bioHeaders-Tools-Python", errors),
        ("Warnings", [path for path, _ in warnings]),
        ("Deletions (not blocked; only as the Tools#206 cleanup)", deletions),
    ):
        if items:
            lines += [f"### {title}", ""] + [f"- {code(p)}" for p in items] + [""]
    if errors:
        lines += [
            f"Open the change against {TOOLS_PYTHON} instead, with "
            "`Refs FAIR-bioHeaders/FAIR-bioHeaders-Tools#N` for the Tools issue. "
            "A maintainer can apply the `python-path-exception` label when a change "
            "here is intended (for example a security fix needed before the "
            "Tools#206 cleanup); it must then also be carried to Tools-Python.",
        ]
    text = "\n".join(lines) + "\n"
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(text)
    else:
        print(text)


def self_test(rules):
    cases = [
        # (status, path, allow, expected bucket)
        ("A", "bioheaders/npp_report.py", False, "error"),
        ("M", "bioheaders/cli.py", False, "error"),
        ("A", "tests/npp_html_test.py", False, "error"),
        ("A", "tests/data/npp/context.yaml", False, "error"),
        ("M", "pyproject.toml", False, "error"),
        ("M", "poetry.lock", False, "error"),
        ("A", "scripts/check_jats_1_4.py", False, "error"),
        ("M", "docs/NPP-PROTOTYPE.md", False, "error"),
        ("M", "specs/005-metadata-json-options/spec.md", False, "error"),
        ("M", "plugins/fair-bioheaders/.claude-plugin/plugin.json", False, "error"),
        ("M", "bioheaders/cli.py", True, "warning"),
        ("M", ".github/workflows/pytest.yaml", False, "warning"),
        ("M", ".github/workflows/pytest.yaml", True, "warning"),
        ("D", "bioheaders/cli.py", False, "deletion"),
        ("M", ".github/workflows/release.yml", False, None),
        ("D", ".github/workflows/release.yml", False, None),
        ("M", ".github/workflows/container.yml", False, "warning"),
        ("D", ".github/workflows/dockerfile.yml", False, "deletion"),
        ("M", "bioheaders/assess/data/rubric.schema.json", False, None),
        ("M", "bioheaders/assess/data/rubric.json", False, "error"),
        ("M", "docs/TERMS.md", False, None),
        ("M", "tests/galaxy_metadata_tool_test.py", False, None),
        ("M", "scripts/audit_declared_references.py", False, None),
        ("M", "galaxy/tools/fair_bioheaders/macros.xml", False, None),
        ("A", "crates/fair-bioheaders-tools/src/lib.rs", False, None),
        ("A", "crates/fair-bioheaders-tools-python/pyproject.toml", False, None),
        ("A", "specs/006-rust-core-read-verify/spec.md", False, None),
        ("M", "AGENTS.md", False, None),
        ("M", "README.md", False, None),
        ("M", "CHANGELOG.md", False, None),
        ("M", ".gitignore", False, None),
        ("M", ".github/workflows/rust.yml", False, None),
        ("M", ".github/workflows/galaxy-tools.yml", False, None),
        ("M", ".claude-plugin/marketplace.json", False, None),
        ("M", "Cargo.toml", False, None),
        ("M", "bioheaders_extra.py", False, None),
    ]
    failures = 0
    for status, path, allow, expected in cases:
        errors, warnings, deletions = evaluate(rules, [(status, path)], allow)
        if errors:
            got = "error"
        elif warnings:
            got = "warning"
        elif deletions:
            got = "deletion"
        else:
            got = None
        if got != expected:
            failures += 1
            print(f"self-test FAIL: {status} {path} allow={allow}: {got} != {expected}")
    text_cases = [
        (escape_property("docs/a,b:c.md"), "docs/a%2Cb%3Ac.md"),
        (escape_property("a\nb%"), "a%0Ab%25"),
        (code("a`b\nc"), "`` a`b\\nc ``"),
        (code("docs/x.md"), "`docs/x.md`"),
    ]
    for got, want in text_cases:
        if got != want:
            failures += 1
            print(f"self-test FAIL: {got!r} != {want!r}")
    total = len(cases) + len(text_cases)
    print(f"self-test: {total - failures}/{total} cases as expected")
    return 1 if failures else 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--rules", required=True)
    parser.add_argument("--base")
    parser.add_argument("--head")
    parser.add_argument("--allow", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(argv)
    rules = load_rules(args.rules)
    if args.self_test:
        return self_test(rules)
    if not (args.base and args.head):
        parser.error("--base and --head are required")
    errors, warnings, deletions = evaluate(
        rules, changed(args.base, args.head), args.allow
    )
    report(errors, warnings, deletions)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
