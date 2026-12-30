# SPDX-License-Identifier: MPL-2.0
"""Release preflight refuses inconsistent independent metadata holders."""

import json
import subprocess
import sys
from pathlib import Path

import pytest

pytest.importorskip(
    "tomllib", reason="release preflight uses Python 3.11+; CI runs it on 3.13"
)
SCRIPT = Path(__file__).resolve().parents[1] / "scripts/check_release_versions.py"


@pytest.fixture
def release(tmp_path):
    files = {
        "pyproject.toml": '[tool.poetry]\nversion="1.2.3"\n',
        "compat/fhr/pyproject.toml": '[project]\nversion="1.2.3"\ndependencies=["fair-bioheaders==1.2.3"]\n',
        "bioheaders/__init__.py": '__version__ = "1.2.3"\n',
        "galaxy/tools/fair_bioheaders/macros.xml": '<macros><token name="@TOOL_VERSION@">1.2.3</token><token name="@VERSION_SUFFIX@">0</token></macros>',
        "plugins/fair-bioheaders/.claude-plugin/plugin.json": json.dumps(
            {"version": "1.2.3"}
        ),
        "Cargo.toml": '[workspace.package]\nversion="0.9.0"\n',
        "CITATION.cff": (
            "title: FAIR-bioHeaders Tools\n"
            "doi: 10.5281/zenodo.6762547\n"
            "preferred-citation:\n  doi: 10.1093/bib/bbae122\n"
            "version: core-v0.9.0\ndate-released: 2026-11-19\n"
        ),
        "CHANGELOG.md": "## 1.2.3 (2026-11-19)\n",
        "README.md": "**1.2.3**, current toolkit\n",
    }
    for name, value in files.items():
        target = tmp_path / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(value)
    return tmp_path


def invoke(root, tag="v1.2.3"):
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--root", str(root), "--tag", tag],
        capture_output=True,
        text=True,
    )


def test_coherent_release_passes(release):
    result = invoke(release)
    assert result.returncode == 0, result.stderr


@pytest.mark.parametrize(
    "name",
    [
        "compat/fhr/pyproject.toml",
        "bioheaders/__init__.py",
        "plugins/fair-bioheaders/.claude-plugin/plugin.json",
        "CHANGELOG.md",
        "README.md",
    ],
)
def test_one_stale_holder_blocks_publication(release, name):
    target = release / name
    target.write_text(target.read_text().replace("1.2.3", "1.2.2"))
    assert invoke(release).returncode == 1


@pytest.mark.parametrize(
    ("field", "old", "new"),
    [
        ("version", "core-v0.9.0", "1.2.3"),
        ("version", "core-v0.9.0", "v0.9.0"),
        ("version", "core-v0.9.0", "core-v0.8.0"),
        ("version", "core-v0.9.0", "core-v0.9.0\nversion: 1.2.3"),
        ("doi", "6762547", "24576019"),  # Tools-Python concept
        ("doi", "6762547", "25218383"),  # individual Rust release
        ("title", "FAIR-bioHeaders Tools", "FHR File Converter"),
    ],
)
def test_citation_requires_tools_identity(release, field, old, new):
    target = release / "CITATION.cff"
    target.write_text(target.read_text().replace(old, new))
    result = invoke(release)
    assert result.returncode == 1
    assert f"CITATION.cff {field} must be" in result.stderr


def test_engine_bump_requires_matching_citation_only(release):
    cargo = release / "Cargo.toml"
    cargo.write_text(cargo.read_text().replace("0.9.0", "0.10.0"))
    result = invoke(release)
    assert result.returncode == 1
    assert "CITATION.cff version must be core-v0.10.0" in result.stderr
    target = release / "CITATION.cff"
    target.write_text(target.read_text().replace("core-v0.9.0", '"core-v0.10.0"'))
    assert invoke(release).returncode == 0


def test_compatibility_dependency_cannot_float(release):
    target = release / "compat/fhr/pyproject.toml"
    target.write_text(target.read_text().replace("==1.2.3", ">=1.2.3"))
    assert invoke(release).returncode == 1


def test_wrong_tag_cannot_reuse_other_version(release):
    assert invoke(release, "v1.2.4").returncode == 1


def test_missing_holder_fails_closed(release):
    (release / "CITATION.cff").unlink()
    assert invoke(release).returncode == 1


def test_invalid_galaxy_suffix_fails(release):
    target = release / "galaxy/tools/fair_bioheaders/macros.xml"
    target.write_text(target.read_text().replace('SUFFIX@">0', 'SUFFIX@">-1'))
    assert invoke(release).returncode == 1


def test_citation_date_must_be_a_calendar_date(release):
    target = release / "CITATION.cff"
    target.write_text(target.read_text().replace("2026-11-19", "2026-02-30"))
    assert invoke(release).returncode == 1


def test_independent_galaxy_revision_is_allowed(release):
    target = release / "galaxy/tools/fair_bioheaders/macros.xml"
    target.write_text(target.read_text().replace('SUFFIX@">0', 'SUFFIX@">1'))
    assert invoke(release).returncode == 0


def test_galaxy_tool_version_is_not_a_package_holder(release):
    # Decision 29 (Tools#206): the wrappers stay in Tools and pin the PUBLISHED
    # toolkit, so a wrapper @TOOL_VERSION@ ahead of this transitional package
    # must not block the preflight; galaxy-tools.yml owns that equality.
    target = release / "galaxy/tools/fair_bioheaders/macros.xml"
    target.write_text(
        target.read_text().replace('TOOL_VERSION@">1.2.3', 'TOOL_VERSION@">1.3.0')
    )
    assert invoke(release).returncode == 0


@pytest.mark.parametrize("quote", ["'", '"'])
def test_quoted_citation_dates_are_allowed(release, quote):
    target = release / "CITATION.cff"
    target.write_text(
        target.read_text().replace("2026-11-19", quote + "2026-11-19" + quote)
    )
    assert invoke(release).returncode == 0


def test_citation_trailing_comments_preserve_values(release):
    target = release / "CITATION.cff"
    text = target.read_text()
    for scalar in (
        "FAIR-bioHeaders Tools",
        "10.5281/zenodo.6762547",
        "core-v0.9.0",
        "2026-11-19",
    ):
        text = text.replace(scalar, f"{scalar}  # release metadata")
    target.write_text(text.replace("core-v0.9.0", '"core-v0.9.0"'))
    result = invoke(release)
    assert result.returncode == 0, result.stderr


@pytest.mark.parametrize("suffix", ["#literal", " extra # comment"])
def test_citation_comment_cannot_hide_wrong_doi(release, suffix):
    target = release / "CITATION.cff"
    target.write_text(target.read_text().replace("6762547", "6762547" + suffix))
    result = invoke(release)
    assert result.returncode == 1
    assert "CITATION.cff doi must be" in result.stderr
