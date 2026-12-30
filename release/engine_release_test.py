# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Release checks for the engine distribution (release/engine_release.py, specs/007)."""

import hashlib
import importlib.util
import io
import json
import re
import tarfile
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "engine_release", ROOT / "release" / "engine_release.py"
)
er = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(er)

CARGO = """[workspace]
members = []

[workspace.package]
version = "{version}"
edition = "2024"

[workspace.dependencies]
fair-bioheaders-tools-bundles = {{ path = "crates/b", version = "{bundles}" }}
pyo3 = {{ version = "0.30" }}
"""


def make_root(tmp_path, version="0.1.0", bundles=None, changelog=True, wasm=None):
    """WASM maps "crate", "npm" and "maven" to the Wasm packages' versions
    (default: the workspace version, the Maven one with -SNAPSHOT)."""
    (tmp_path / "Cargo.toml").write_text(
        CARGO.format(version=version, bundles=bundles or version)
    )
    (tmp_path / "crates").mkdir()
    wasm = {"crate": version, "npm": version, "maven": f"{version}-SNAPSHOT"} | (
        wasm or {}
    )
    crate = tmp_path / er.WASM_CRATE
    (crate / "js").mkdir(parents=True)
    (crate / "java").mkdir()
    (crate / "Cargo.toml").write_text(
        f'[package]\nname = "fhcore-wasm"\nversion = "{wasm["crate"]}"\n'
    )
    (crate / "js" / "package.json").write_text(
        json.dumps({"name": er.NPM_NAME, "version": wasm["npm"]})
    )
    (crate / "java" / "pom.xml").write_text(
        f"<project><groupId>{er.MAVEN_GROUP}</groupId>\n"
        f"  <artifactId>{er.MAVEN_ARTIFACT}</artifactId>\n"
        f"  <version>{wasm['maven']}</version></project>\n"
    )
    data = tmp_path / "crates" / "fair-bioheaders-tools-bundles" / "data"
    data.mkdir(parents=True)
    (data / "bundle.json").write_text(json.dumps({"releases": {}, "files": {}}))
    (tmp_path / "CITATION.cff").write_text(
        "title: FAIR-bioHeaders Tools\ndoi: 10.5281/zenodo.6762547\n"
        "preferred-citation:\n  title: A paper\n  doi: 10.1093/bib/bbae122\n"
        f"version: core-v{version}\ndate-released: 2026-11-19\n"
    )
    if changelog:
        (tmp_path / "crates" / "CHANGELOG.md").write_text(
            "# Core\n\n## 0.2.0\n\nLater.\n\n## 0.1.0\n\nFirst release.\n- item\n\n## 0.0.9\n\nOld.\n"
        )
    return tmp_path


FILLED_NOTICES = "third_party_libraries:\n- package_name: a\n  licenses:\n  - license: MIT\n    text: |\n      MIT\n"


def make_wheel(
    path,
    name="fair-bioheaders-tools",
    version="0.1.0",
    licences=er.LICENSE_FILES,
    notices=FILLED_NOTICES,
):
    stem = path.name.split("-")[0]
    info = f"{stem}-{version}.dist-info"
    with zipfile.ZipFile(path, "w") as wheel:
        wheel.writestr(
            f"{info}/METADATA",
            f"Metadata-Version: 2.4\nName: {name}\nVersion: {version}\n\nReadme\n",
        )
        for licence in licences:
            text = notices if licence == er.NOTICES else "text\n"
            wheel.writestr(f"{info}/licenses/{licence}", text)


def make_sdist(path, licences=er.LICENSE_FILES, notices=FILLED_NOTICES):
    top = path.name[: -len(".tar.gz")]
    with tarfile.open(path, "w:gz") as sdist:
        for member in [*licences, "pyproject.toml", "crates/x/LICENSE"]:
            data = (notices if member == er.NOTICES else "text\n").encode()
            info = tarfile.TarInfo(f"{top}/{member}")
            info.size = len(data)
            sdist.addfile(info, io.BytesIO(data))


UNFILLED_NOTICES = FILLED_NOTICES + "  - license: X\n    text: NOT FOUND\n"
#: The licence files of a release cut before Tools#237 (core-v0.1.0).
LEGACY = dict(licences=("LICENSE", er.NOTICES), notices=UNFILLED_NOTICES)
#: The licence files of a release cut before engine 0.3.0 (core-v0.2.0).
BEFORE_CPYTHON = dict(licences=("LICENSE", er.NOTICES, er.SUPPLEMENT))


def make_dist(directory, version="0.1.0", **licences):
    directory.mkdir(exist_ok=True)
    for name in er.expected_files(version):
        if name.endswith(".whl"):
            make_wheel(directory / name, version=version, **licences)
        else:
            make_sdist(directory / name, **licences)
    return directory


@pytest.mark.parametrize("tag", ["core-v0.1.0", "core-v1.20.3"])
def test_tag_shape_accepted(tag):
    assert er.TAG_RE.match(tag)


@pytest.mark.parametrize(
    "tag",
    [
        "v0.1.0",
        "core-v0.1",
        "core-v0.1.0-rc1",
        "core-v01.0.0",
        "core-0.1.0",
        "core-v0.1.0 ",
    ],
)
def test_bad_tags_refused(tmp_path, tag):
    with pytest.raises(er.CheckError, match="not core-v"):
        er.preflight(tag, make_root(tmp_path))


def test_preflight_returns_version_and_notes(tmp_path):
    version, notes = er.preflight("core-v0.1.0", make_root(tmp_path))
    assert version == "0.1.0"
    assert notes == "First release.\n- item\n"


def test_preflight_refuses_version_mismatch(tmp_path):
    with pytest.raises(er.CheckError, match="does not match workspace version 0.1.0"):
        er.preflight("core-v0.1.1", make_root(tmp_path))


def test_preflight_refuses_development_version(tmp_path):
    with pytest.raises(er.CheckError, match="not a final release"):
        er.preflight("core-v0.1.0", make_root(tmp_path, version="0.1.0-dev"))


def test_preflight_refuses_bundles_mismatch(tmp_path):
    with pytest.raises(er.CheckError, match="bundles dependency version"):
        er.preflight("core-v0.1.0", make_root(tmp_path, bundles="0.1.0-dev"))


def write_bundle(root, manifest):
    data = root / "crates" / "fair-bioheaders-tools-bundles" / "data"
    (data / "bundle.json").write_text(json.dumps(manifest))


def test_preflight_refuses_a_prepared_bundle(tmp_path):
    root = make_root(tmp_path)
    write_bundle(root, {"releases": {}, "prepared": {"v1.0.0": {"commit": "6c89838"}}})
    with pytest.raises(
        er.CheckError, match=r"prepared Specification releases: v1\.0\.0 \(6c89838\)"
    ):
        er.preflight("core-v0.1.0", root)


def test_preflight_refuses_files_labelled_prepared(tmp_path):
    # A tag refresh that left prepared labels behind must not pass (specs/020 M1).
    root = make_root(tmp_path)
    files = {
        "fhr-3.0.json": {"label": "prepared"},
        "fhr-2.1.json": {"label": "released"},
    }
    write_bundle(root, {"releases": {}, "files": files})
    with pytest.raises(er.CheckError, match="files labelled prepared: fhr-3.0.json"):
        er.preflight("core-v0.1.0", root)


@pytest.mark.parametrize("content", [None, "{not json"])
def test_preflight_refuses_a_missing_or_broken_bundle(tmp_path, content):
    root = make_root(tmp_path)
    path = root / "crates" / "fair-bioheaders-tools-bundles" / "data" / "bundle.json"
    if content is None:
        path.unlink()
    else:
        path.write_text(content)
    with pytest.raises(er.CheckError, match="cannot read the contract bundle"):
        er.preflight("core-v0.1.0", root)


@pytest.mark.parametrize(
    "manifest, match",
    [
        ([], "is not a JSON object"),
        ({"files": [1]}, "malformed 'files' table"),
        ({"files": {"a": "prepared"}}, "malformed 'files' table"),
        ({"prepared": ["v1.0.0"]}, "malformed 'prepared' table"),
        ({"prepared": {"v1.0.0": "6c89838"}}, "malformed 'prepared' table"),
    ],
)
def test_preflight_refuses_a_malformed_bundle(tmp_path, manifest, match):
    root = make_root(tmp_path)
    write_bundle(root, manifest)
    with pytest.raises(er.CheckError, match=match):
        er.preflight("core-v0.1.0", root)


def test_preflight_accepts_a_bundle_without_prepared_releases(tmp_path):
    root = make_root(tmp_path)
    write_bundle(root, {"releases": {}})
    assert er.preflight("core-v0.1.0", root)[0] == "0.1.0"


@pytest.mark.parametrize(
    "wasm, where",
    [
        (dict(crate="0.0.9"), "fair-bioheaders-tools-wasm/Cargo.toml"),
        (dict(npm="0.0.9"), "js/package.json"),
        (dict(maven="0.0.9-SNAPSHOT"), "java/pom.xml"),
    ],
)
def test_preflight_refuses_wasm_version_mismatch(tmp_path, wasm, where):
    with pytest.raises(er.CheckError, match=f"{re.escape(where)} version '0.0.9'"):
        er.preflight("core-v0.1.0", make_root(tmp_path, wasm=wasm))


def test_preflight_accepts_a_released_maven_version(tmp_path):
    root = make_root(tmp_path, wasm=dict(maven="0.1.0"))
    assert er.preflight("core-v0.1.0", root)[0] == "0.1.0"


def test_preflight_refuses_missing_changelog_entry(tmp_path):
    root = make_root(tmp_path)
    (root / "crates" / "CHANGELOG.md").write_text("# Core\n\n## 0.0.9\n\nOld.\n")
    with pytest.raises(er.CheckError, match="no '## 0.1.0' entry"):
        er.preflight("core-v0.1.0", root)


@pytest.mark.parametrize(
    ("old", "new", "message"),
    [
        ("version: core-v0.1.0", "version: 0.1.0", "version must be core-v0.1.0"),
        ("version: core-v0.1.0", "version: v0.1.0", "version must be"),
        ("version: core-v0.1.0", "version: core-v0.0.9", "version must be"),
        ("version: core-v0.1.0", "version: core-v0.1.0\nversion: 1", "version must"),
        ("version: core-v0.1.0\n", "", "version must be"),
        ("zenodo.6762547", "zenodo.24576019", "doi must be"),
        ("zenodo.6762547", "zenodo.6762547#literal", "doi must be"),
        ("zenodo.6762547", "zenodo.6762547 extra # comment", "doi must be"),
        ("title: FAIR-bioHeaders Tools", "title: FHR File Converter", "title must"),
        ("2026-11-19", "2026-02-30", "date-released must be"),
        ("2026-11-19", "20261119", "date-released must be"),
        ("date-released: 2026-11-19\n", "", "date-released must be"),
    ],
)
def test_preflight_refuses_a_stale_citation(tmp_path, old, new, message):
    root = make_root(tmp_path)
    path = root / "CITATION.cff"
    text = path.read_text()
    assert old in text
    path.write_text(text.replace(old, new, 1))
    with pytest.raises(er.CheckError, match=message):
        er.preflight("core-v0.1.0", root)


def test_preflight_refuses_a_missing_citation(tmp_path):
    root = make_root(tmp_path)
    (root / "CITATION.cff").unlink()
    with pytest.raises(er.CheckError, match="cannot read CITATION.cff"):
        er.preflight("core-v0.1.0", root)


@pytest.mark.parametrize("quote", ["", "'", '"'])
def test_citation_accepts_quotes_and_trailing_comments(tmp_path, quote):
    root = make_root(tmp_path)
    path = root / "CITATION.cff"
    text = path.read_text()
    for value in ("FAIR-bioHeaders Tools", "core-v0.1.0", "2026-11-19"):
        text = text.replace(value, f"{quote}{value}{quote}  # release metadata")
    path.write_text(text)
    er.preflight("core-v0.1.0", root)


def test_citation_date_is_the_changelog_date(tmp_path):
    root = make_root(tmp_path)
    path = root / "crates" / "CHANGELOG.md"
    path.write_text(path.read_text().replace("## 0.1.0", "## 0.1.0 — 2026-11-19"))
    er.preflight("core-v0.1.0", root)
    path.write_text(path.read_text().replace("2026-11-19", "2026-11-20"))
    with pytest.raises(er.CheckError, match="differs from"):
        er.preflight("core-v0.1.0", root)
    # A date in the entry's text is not the heading's.
    path.write_text("# Core\n\n## 0.1.0\n2020-01-01 was long ago.\n")
    er.preflight("core-v0.1.0", root)


def test_repository_citation_names_the_workspace_version():
    """A release pull request that forgets CITATION.cff fails here."""
    er.citation(er.workspace_versions()[0])


def write_workflow(root, *lines):
    path = root / ".github" / "workflows" / "engine-python.yml"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        "jobs:\n  toolkit:\n    env:\n" + "".join(f"      {line}\n" for line in lines)
    )


@pytest.mark.parametrize("value", ["''", '""', "", "'' # cleared"])
def test_preflight_accepts_cleared_toolkit_transition(tmp_path, value):
    root = make_root(tmp_path)
    write_workflow(root, f"TOOLKIT_ABI_TRANSITION: {value}")
    assert er.preflight("core-v0.1.0", root)[0] == "0.1.0"


@pytest.mark.parametrize("value", ["'0.3'", "0.3", '"0.3" # pending'])
def test_preflight_refuses_pending_toolkit_transition(tmp_path, value):
    root = make_root(tmp_path)
    write_workflow(root, f"TOOLKIT_ABI_TRANSITION: {value}")
    with pytest.raises(er.CheckError, match="TOOLKIT_ABI_TRANSITION is .*0.3"):
        er.preflight("core-v0.1.0", root)


@pytest.mark.parametrize("lines", [(), ("TOOLKIT_ABI_TRANSITION: ''",) * 2])
def test_preflight_refuses_missing_or_repeated_transition_marker(tmp_path, lines):
    root = make_root(tmp_path)
    write_workflow(root, "TOOLKIT_COMMIT: abc", *lines)
    with pytest.raises(er.CheckError, match="exactly once"):
        er.preflight("core-v0.1.0", root)


def test_repository_workflow_has_one_transition_marker():
    """preflight reads the real engine-python.yml (a pending value is allowed
    here: the ABI-changing PR sets it, and only a release refuses it)."""
    text = (ROOT / ".github" / "workflows" / "engine-python.yml").read_text()
    assert len(er.TRANSITION_RE.findall(text)) == 1


def test_minimal_reader_matches_tomllib(tmp_path, monkeypatch):
    root = make_root(tmp_path, version="0.3.0", bundles="0.3.0")
    monkeypatch.setattr(er, "tomllib", None)
    assert er.workspace_versions(root) == ("0.3.0", "0.3.0")
    assert er.workspace_versions(ROOT)[0] == er.workspace_versions(ROOT)[1]


@pytest.mark.parametrize(
    "cargo, python",
    [("0.1.0", "0.1.0"), ("0.1.0-dev", "0.1.0.dev0"), ("1.2.3-rc.2", "1.2.3rc2")],
)
def test_pep440_mapping(cargo, python):
    assert er.pep440(cargo) == python


def test_repository_versions_are_consistent():
    version, bundles = er.workspace_versions()
    assert bundles == version
    assert set(er.wasm_versions().values()) == {version}


def test_check_dist_accepts_exact_set(tmp_path):
    names = er.check_dist(make_dist(tmp_path / "dist"), "0.1.0")
    assert len(names) == 8 and sum(n.endswith(".whl") for n in names) == 7


@pytest.mark.parametrize(
    "intruder",
    [
        "fair_bioheaders-0.1.0-py3-none-any.whl",
        "fhr-0.14.0-py3-none-any.whl",
        "fair_bioheaders-0.14.0.tar.gz",
        "fair_bioheaders_tools-0.1.0-cp39-abi3-linux_x86_64.whl",
        "fair_bioheaders_tools-0.1.0-cp39-abi3-win_arm64.whl",
        "notes.txt",
    ],
)
def test_check_dist_refuses_any_other_file(tmp_path, intruder):
    dist = make_dist(tmp_path / "dist")
    (dist / intruder).write_bytes(b"x")
    with pytest.raises(
        er.CheckError, match="unexpected files: " + intruder.replace(".", r"\.")
    ):
        er.check_dist(dist, "0.1.0")


def test_check_dist_refuses_missing_wheel(tmp_path):
    dist = make_dist(tmp_path / "dist")
    (dist / "fair_bioheaders_tools-0.1.0-cp39-abi3-win_amd64.whl").unlink()
    with pytest.raises(er.CheckError, match="missing files: .*win_amd64"):
        er.check_dist(dist, "0.1.0")


def test_check_dist_refuses_wrong_version(tmp_path):
    with pytest.raises(er.CheckError, match="missing files"):
        er.check_dist(make_dist(tmp_path / "dist", version="0.1.0"), "0.1.1")


def test_check_dist_refuses_metadata_mismatch(tmp_path):
    dist = make_dist(tmp_path / "dist")
    make_wheel(
        dist / "fair_bioheaders_tools-0.1.0-cp39-abi3-macosx_11_0_arm64.whl", name="fhr"
    )
    with pytest.raises(er.CheckError, match="METADATA says fhr 0.1.0"):
        er.check_dist(dist, "0.1.0")


WIN = "fair_bioheaders_tools-0.1.0-cp39-abi3-win_amd64.whl"


@pytest.mark.parametrize("licence", er.LICENSE_FILES)
def test_check_dist_refuses_wheel_without_licence_file(tmp_path, licence):
    dist = make_dist(tmp_path / "dist")
    make_wheel(dist / WIN, licences=[f for f in er.LICENSE_FILES if f != licence])
    with pytest.raises(
        er.CheckError, match=f"win_amd64.whl: no .dist-info/licenses/{licence}"
    ):
        er.check_dist(dist, "0.1.0")


def test_check_dist_refuses_wheel_notices_with_missing_texts(tmp_path):
    dist = make_dist(tmp_path / "dist")
    make_wheel(dist / WIN, notices=UNFILLED_NOTICES)
    with pytest.raises(
        er.CheckError, match="win_amd64.whl: THIRD-PARTY-LICENSES.yaml has NOT FOUND"
    ):
        er.check_dist(dist, "0.1.0")


@pytest.mark.parametrize("licence", er.LICENSE_FILES)
def test_check_dist_refuses_sdist_without_licence_file(tmp_path, licence):
    dist = make_dist(tmp_path / "dist")
    make_sdist(
        dist / "fair_bioheaders_tools-0.1.0.tar.gz",
        licences=[f for f in er.LICENSE_FILES if f != licence],
    )
    with pytest.raises(er.CheckError, match=f"tar.gz: no top-level {licence}"):
        er.check_dist(dist, "0.1.0")


def test_check_dist_refuses_sdist_notices_with_missing_texts(tmp_path):
    dist = make_dist(tmp_path / "dist")
    make_sdist(dist / "fair_bioheaders_tools-0.1.0.tar.gz", notices=UNFILLED_NOTICES)
    with pytest.raises(
        er.CheckError, match="0.1.0.tar.gz: THIRD-PARTY-LICENSES.yaml has NOT FOUND"
    ):
        er.check_dist(dist, "0.1.0")


def test_recovery_accepts_a_release_cut_before_the_supplement(tmp_path):
    """Review finding on #238: pypi-recovery re-checks an existing tag's files,
    and core-v0.1.0 has no supplement and NOT FOUND notices."""
    dist = make_dist(tmp_path / "dist", **LEGACY)
    assert len(er.check_dist(dist, "0.1.0", recovery=True)) == 8
    with pytest.raises(er.CheckError, match="no .dist-info/licenses/THIRD-PARTY"):
        er.check_dist(dist, "0.1.0")
    assert er.main(["check-dist", str(dist), "--version", "0.1.0", "--recovery"]) == 0


def test_recovery_still_requires_licence_and_notices(tmp_path):
    dist = make_dist(tmp_path / "dist", **LEGACY)
    make_wheel(dist / WIN, licences=("LICENSE",), notices=UNFILLED_NOTICES)
    with pytest.raises(
        er.CheckError,
        match="win_amd64.whl: no .dist-info/licenses/THIRD-PARTY-LICENSES.yaml",
    ):
        er.check_dist(dist, "0.1.0", recovery=True)


def test_recovery_keeps_the_complete_rule_for_releases_with_the_supplement(tmp_path):
    dist = make_dist(tmp_path / "dist")
    assert len(er.check_dist(dist, "0.1.0", recovery=True)) == 8
    make_wheel(dist / WIN, **LEGACY)
    with pytest.raises(er.CheckError) as error:
        er.check_dist(dist, "0.1.0", recovery=True)
    assert (
        "win_amd64.whl: no .dist-info/licenses/THIRD-PARTY-LICENSES-SUPPLEMENT"
        in str(error.value)
    )
    assert "win_amd64.whl: THIRD-PARTY-LICENSES.yaml has NOT FOUND" in str(error.value)


def test_recovery_accepts_a_release_cut_before_the_cpython_licence(tmp_path):
    """core-v0.2.0 carries the supplement but not the CPython licence."""
    dist = make_dist(tmp_path / "dist", **BEFORE_CPYTHON)
    assert len(er.check_dist(dist, "0.1.0", recovery=True)) == 8
    with pytest.raises(
        er.CheckError, match=f"no .dist-info/licenses/{er.CPYTHON_LICENSE}"
    ):
        er.check_dist(dist, "0.1.0")


def test_recovery_requires_the_cpython_licence_everywhere_once_carried(tmp_path):
    dist = make_dist(tmp_path / "dist")
    make_wheel(dist / WIN, **BEFORE_CPYTHON)
    with pytest.raises(
        er.CheckError,
        match=f"win_amd64.whl: no .dist-info/licenses/{er.CPYTHON_LICENSE}",
    ) as error:
        er.check_dist(dist, "0.1.0", recovery=True)
    assert str(error.value).count(er.CPYTHON_LICENSE) == 1


def test_only_recovery_relaxes_the_licence_rule():
    workflow = (ROOT / ".github" / "workflows" / "release.yml").read_text()
    lines = [line for line in workflow.splitlines() if "check-dist" in line]
    assert len(lines) == 2
    assert lines[0].endswith('--version "${GITHUB_REF_NAME#core-v}"')
    assert lines[1].endswith('--version "${TAG#core-v}" --recovery')


@pytest.mark.parametrize(
    "text",
    [
        "    text: NOT FOUND\n",
        "  - text: 'NOT FOUND'\n",
        '    text: "NOT FOUND"\n',
        "    text:\n      NOT FOUND\n",
        "    text: NOT FOUND\r\n",
        '      "text": "NOT FOUND",\n',
    ],
)
def test_not_found_pattern_matches_any_scalar_form(text):
    assert er.NOT_FOUND_RE.search(text)


@pytest.mark.parametrize(
    "text",
    [
        "    text: |\n      NOT FOUND in a sentence\n",
        "    text: NOT FOUNDS\n",
        "    text: \"NOT FOUND'\n",
        "    license: NOT FOUND\n",
    ],
)
def test_not_found_pattern_ignores_real_texts(text):
    assert not er.NOT_FOUND_RE.search(text)


def bundle(*libs, root="fair-bioheaders-tools-python"):
    return {"root_name": root, "third_party_libraries": list(libs)}


def lib(name, version, expression, texts=None):
    return {
        "package_name": name,
        "package_version": version,
        "repository": f"https://example.org/{name}",
        "license": expression,
        "licenses": [{"license": k, "text": v} for k, v in (texts or {}).items()],
    }


def supplied(name, version, expression, *licences):
    entry = lib(name, version, expression)
    entry["licenses"] = [
        {
            "license": x,
            "text": f"{x} text\n",
            "text_sources": [f"https://example.org/{x}"],
        }
        for x in licences
    ]
    return entry


GENERATED = bundle(
    lib("found", "1.0.0", "MIT", {"MIT": "MIT text"}),
    lib(
        "dual",
        "0.2.0",
        "MIT/Apache-2.0",
        {"MIT": "NOT FOUND", "Apache-2.0": "NOT FOUND"},
    ),
    lib("mpl", "15.1.0", "MPL-2.0+", {"MPL-2.0+": "NOT FOUND"}),
)
SUPPLEMENTED = bundle(
    supplied("dual", "0.2.0", "MIT/Apache-2.0", "MIT", "Apache-2.0"),
    supplied("mpl", "15.1.0", "MPL-2.0+", "MPL-2.0+"),
)


def test_notices_accepts_complete_supplement():
    keys = er.check_notices(GENERATED, SUPPLEMENTED, FILLED_NOTICES)
    assert keys == [("dual", "0.2.0"), ("mpl", "15.1.0")]


def test_notices_refuses_missing_entry_and_text():
    supplement = bundle(supplied("dual", "0.2.0", "MIT/Apache-2.0", "MIT"))
    with pytest.raises(er.CheckError) as error:
        er.check_notices(GENERATED, supplement)
    assert "dual 0.2.0: no supplement text for Apache-2.0" in str(error.value)
    assert "mpl 15.1.0: NOT FOUND licence text has no supplement entry" in str(
        error.value
    )


def test_notices_refuses_version_mismatch_as_missing_and_stale():
    supplement = bundle(
        supplied("dual", "0.2.0", "MIT/Apache-2.0", "MIT", "Apache-2.0"),
        supplied("mpl", "15.0.0", "MPL-2.0+", "MPL-2.0+"),
    )
    with pytest.raises(er.CheckError) as error:
        er.check_notices(GENERATED, supplement)
    assert "mpl 15.1.0: NOT FOUND licence text has no supplement entry" in str(
        error.value
    )
    assert "stale supplement entry mpl 15.0.0" in str(error.value)


def test_notices_refuses_stale_entries_and_licences():
    supplement = bundle(
        *SUPPLEMENTED["third_party_libraries"][:1],
        supplied("mpl", "15.1.0", "MPL-2.0+", "MPL-2.0+", "MIT"),
        supplied("found", "1.0.0", "MIT", "MIT"),
    )
    with pytest.raises(er.CheckError) as error:
        er.check_notices(GENERATED, supplement)
    assert "mpl 15.1.0: stale supplement text for MIT" in str(error.value)
    assert "stale supplement entry found 1.0.0" in str(error.value)


@pytest.mark.parametrize(
    "change, message",
    [
        ({"license": "MIT OR Apache-2.0"}, "supplement licence 'MIT OR Apache-2.0'"),
        ({"text": "NOT FOUND"}, "empty supplement text for MIT"),
        ({"text": "  \n"}, "empty supplement text for MIT"),
        ({"text_sources": []}, "MIT needs https text_sources"),
        ({"text_sources": ["http://example.org/x"]}, "MIT needs https text_sources"),
    ],
)
def test_notices_refuses_bad_entries(change, message):
    supplement = json.loads(json.dumps(SUPPLEMENTED))
    entry = supplement["third_party_libraries"][0]
    if "license" in change:
        entry.update(change)
    else:
        entry["licenses"][0].update(change)
    with pytest.raises(er.CheckError, match=message.replace("(", r"\(")):
        er.check_notices(GENERATED, supplement)


def test_notices_refuses_duplicates_and_wrong_root():
    entry = SUPPLEMENTED["third_party_libraries"][1]
    supplement = bundle(*SUPPLEMENTED["third_party_libraries"], entry, root="other")
    with pytest.raises(er.CheckError) as error:
        er.check_notices(GENERATED, supplement)
    assert "supplement lists mpl 15.1.0 twice" in str(error.value)
    assert "supplement root_name 'other'" in str(error.value)


def test_notices_refuses_unfilled_committed_notices():
    with pytest.raises(er.CheckError, match="still has NOT FOUND licence texts"):
        er.check_notices(GENERATED, SUPPLEMENTED, "x:\n    text: NOT FOUND\n")


def test_notices_cli(tmp_path, capsys):
    generated = tmp_path / "generated.json"
    generated.write_text(json.dumps(GENERATED))
    supplement = tmp_path / "supplement.json"
    supplement.write_text(json.dumps(SUPPLEMENTED))
    notices = tmp_path / "notices.yaml"
    notices.write_text(FILLED_NOTICES)
    args = ["notices", "--generated", str(generated), "--supplement", str(supplement)]
    assert er.main(args + ["--notices", str(notices)]) == 0
    assert "2 crates supplemented" in capsys.readouterr().out
    supplement.write_text(json.dumps(bundle()))
    assert er.main(args + ["--notices", str(notices)]) == 1
    assert "no supplement entry" in capsys.readouterr().err
    assert er.main(args + ["--notices", str(tmp_path / "absent.yaml")]) == 1


def test_repository_supplement_is_well_formed():
    """Every committed supplement text has https sources; the committed
    notices carry no NOT FOUND text (the CI notices job checks completeness
    against a fresh cargo-bundle-licenses run)."""
    supplement = json.loads((er.CRATE / er.SUPPLEMENT).read_text(encoding="utf-8"))
    for entry in supplement["third_party_libraries"]:
        for item in entry["licenses"]:
            assert item["text"].strip() and item["text"] != er.NOT_FOUND
            assert all(u.startswith("https://") for u in item["text_sources"])
    notices = (er.CRATE / er.NOTICES).read_text(encoding="utf-8")
    assert not er.NOT_FOUND_RE.search(notices)


def test_sums_round_trip_and_tamper(tmp_path):
    dist = make_dist(tmp_path / "dist")
    written = er.write_sums(dist)
    assert er.verify_sums(dist) == written
    lines = (dist / er.SUMS).read_text().splitlines()
    assert len(lines) == 8 and lines == sorted(
        lines, key=lambda line: line.split("  ")[1]
    )
    (dist / written[0]).write_bytes(b"tampered")
    with pytest.raises(er.CheckError, match="does not match SHA256SUMS"):
        er.verify_sums(dist)


def test_sums_refuse_unlisted_and_absent_files(tmp_path):
    dist = make_dist(tmp_path / "dist")
    er.write_sums(dist)
    (dist / "extra.whl").write_bytes(b"x")
    with pytest.raises(er.CheckError, match="files not in SHA256SUMS: extra.whl"):
        er.verify_sums(dist)
    (dist / "extra.whl").unlink()
    (dist / er.expected_files("0.1.0")[0]).unlink()
    with pytest.raises(er.CheckError, match="listed but absent"):
        er.verify_sums(dist)


def test_cli_exit_status(tmp_path, capsys):
    assert (
        er.main(["check-dist", str(make_dist(tmp_path / "d")), "--version", "0.1.0"])
        == 0
    )
    assert er.main(["check-dist", str(tmp_path / "d"), "--version", "9.9.9"]) == 1
    assert "missing files" in capsys.readouterr().err


def test_engine_licence_is_the_repository_licence():
    crate = ROOT / "crates" / "fair-bioheaders-tools-python"
    assert (crate / "LICENSE").read_bytes() == (ROOT / "LICENSE").read_bytes()
    assert (crate / "THIRD-PARTY-LICENSES.yaml").is_file()
    pyproject = (crate / "pyproject.toml").read_text(encoding="utf-8")
    assert (
        'license-files = ["LICENSE", "THIRD-PARTY-LICENSES.yaml", '
        '"THIRD-PARTY-LICENSES-SUPPLEMENT.json", "CPYTHON-3.13.16-LICENSE.txt"]'
        in pyproject
    )


def test_cpython_licence_copy_matches_the_engine_crate():
    """The wheel's PSF text is the one html_entities.rs names (PEP 639
    license-files cannot reach outside the python crate, so it is a copy)."""
    original = (
        ROOT / "crates" / "fair-bioheaders-tools" / "licenses" / er.CPYTHON_LICENSE
    )
    copy = ROOT / "crates" / "fair-bioheaders-tools-python" / er.CPYTHON_LICENSE
    assert copy.read_bytes() == original.read_bytes()
    assert er.CPYTHON_LICENSE in (
        ROOT / "crates" / "fair-bioheaders-tools" / "src" / "html_entities.rs"
    ).read_text(encoding="utf-8")


TOOLING = sorted(
    p.name for p in (ROOT / "release").iterdir() if p.is_file() and p.suffix != ".pyc"
)


def test_tracked_tooling_directory_is_refused_as_a_staging_area():
    """Review finding on #233: release.yml staged artifacts in release/, which
    already holds the tracked tooling, so check-dist failed on a real tag."""
    with pytest.raises(er.CheckError, match="holds files tracked by git"):
        er.check_dist(ROOT / "release", "0.1.0")
    with pytest.raises(er.CheckError, match="holds files tracked by git"):
        er.write_sums(ROOT / "release")
    with pytest.raises(er.CheckError, match="holds files tracked by git"):
        er.verify_sums(ROOT / "release")


def test_tooling_files_mixed_into_artifacts_are_unexpected(tmp_path):
    """The failure the review reproduced: a copy of release/ plus the eight
    artifacts is not the release set."""
    staged = make_dist(tmp_path / "release")
    for name in TOOLING:
        (staged / name).write_bytes((ROOT / "release" / name).read_bytes())
    assert "engine_release.py" in TOOLING and "ENGINE-RELEASE.md" in TOOLING
    with pytest.raises(er.CheckError, match="unexpected files: .*engine_release.py"):
        er.check_dist(staged, "0.1.0")


def test_workflow_stages_outside_the_checkout():
    """release.yml stages, hashes, attests, releases and publishes from
    $RUNNER_TEMP/release-dist, never from the tracked release/ directory."""
    workflow = (ROOT / ".github" / "workflows" / "release.yml").read_text()
    assert "release-dist" in workflow
    for bad in ("check-dist release ", "sums release", "path: release\n", "release/*"):
        assert bad not in workflow, bad


def test_notices_shared_supplement_root():
    """The Wasm workspace's notices use the Python crate's supplement."""
    generated = dict(GENERATED, root_name=er.WASM_ROOT_NAME)
    with pytest.raises(er.CheckError, match="supplement root_name"):
        er.check_notices(generated, SUPPLEMENTED)
    assert er.check_notices(
        generated, SUPPLEMENTED, supplement_root="fair-bioheaders-tools-python"
    )


WASM_MODULE = er.WASM_MAGIC + b"module"
WASM_NOTICES = f"root_name: {er.WASM_ROOT_NAME}\n" + FILLED_NOTICES


def wasm_pom(mv, extra=""):
    """A consumer pom as flatten-maven-plugin writes it (ossrh mode)."""
    metadata = "".join(f"  <{e}>x</{e}>\n" for e in er.POM_REQUIRED)
    return (
        f"<project><groupId>{er.MAVEN_GROUP}</groupId>\n  <artifactId>{er.MAVEN_ARTIFACT}</artifactId>\n"
        f"  <version>{mv}</version>\n{metadata}{extra}</project>\n"
    )


def make_wasm(
    directory,
    version="0.1.0",
    maven_version=None,
    npm=None,
    jar=None,
    module=WASM_MODULE,
    pom=None,
):
    """The Wasm release artifacts as packaging/build.sh writes them. NPM and
    JAR map member names to bytes (None: leave the member out)."""
    mv = maven_version or version
    directory.mkdir(exist_ok=True)
    (directory / f"fhcore-{version}.wasm").write_bytes(module)
    manifest = {
        "name": er.NPM_NAME,
        "version": version,
        "license": "MPL-2.0",
        "exports": {".": "./index.js", "./fhcore.wasm": "./fhcore.wasm"},
    }
    members = {name: b"text\n" for name in er.NPM_FILES}
    members.update(
        {
            "package.json": json.dumps(manifest).encode(),
            "fhcore.wasm": module,
            er.NOTICES: WASM_NOTICES.encode(),
        }
    )
    members.update(npm or {})
    with tarfile.open(directory / f"fair-bioheaders-core-{version}.tgz", "w:gz") as tgz:
        for name, data in members.items():
            if data is None:
                continue
            info = tarfile.TarInfo(f"package/{name}")
            info.size = len(data)
            tgz.addfile(info, io.BytesIO(data))
    base = f"{er.MAVEN_ARTIFACT}-{mv}"
    entries = {f"META-INF/{name}": b"text\n" for name in er.LICENSE_FILES}
    entries[f"META-INF/{er.NOTICES}"] = WASM_NOTICES.encode()
    for name in ("FhcoreModule.meta", "FhcoreModule.class", "FhCore.class"):
        entries[er.JAR_PACKAGE + name] = b"x"
    entries[er.JAR_PACKAGE + "fhcore.wasm"] = module
    entries[er.JAR_PACKAGE + er.JAR_MODULE_SHA] = (
        hashlib.sha256(module).hexdigest() + "\n"
    ).encode()
    entries["META-INF/MANIFEST.MF"] = (
        f"Manifest-Version: 1.0\r\nAutomatic-Module-Name: {er.JAR_MODULE_NAME}\r\n"
    ).encode()
    entries[f"META-INF/maven/{er.MAVEN_GROUP}/{er.MAVEN_ARTIFACT}/pom.properties"] = (
        f"artifactId={er.MAVEN_ARTIFACT}\nversion={mv}\n".encode()
    )
    entries.update(jar or {})
    with zipfile.ZipFile(directory / f"{base}.jar", "w") as archive:
        for name, data in entries.items():
            if data is not None:
                archive.writestr(name, data)
    with zipfile.ZipFile(directory / f"{base}-sources.jar", "w") as archive:
        archive.writestr(er.JAR_PACKAGE + "FhCore.java", "class FhCore {}")
    with zipfile.ZipFile(directory / f"{base}-javadoc.jar", "w") as archive:
        archive.writestr("index.html", "<html></html>")
    (directory / f"{base}.pom").write_text(pom or wasm_pom(mv))
    return directory


def test_check_wasm_accepts_the_packaged_set(tmp_path):
    assert er.check_wasm(make_wasm(tmp_path / "w"), "0.1.0") == er.wasm_files("0.1.0")
    snapshot = make_wasm(tmp_path / "s", maven_version="0.1.0-SNAPSHOT")
    assert er.check_wasm(snapshot, "0.1.0", "0.1.0-SNAPSHOT")
    with pytest.raises(er.CheckError, match="missing files"):
        er.check_wasm(snapshot, "0.1.0")


@pytest.mark.parametrize(
    "change, message",
    [
        (dict(npm={"LICENSE": None}), "are not"),
        (dict(npm={"extra.js": b"x"}), "are not"),
        (
            dict(
                npm={
                    "package.json": b'{"name": "@fair-bioheaders/core", "version": "0.1.0", "license": "MPL-2.0", "private": true}'
                }
            ),
            "is private",
        ),
        (
            dict(
                npm={
                    "package.json": b'{"name": "other", "version": "0.1.0", "license": "MPL-2.0"}'
                }
            ),
            "package.json says other",
        ),
        (dict(npm={"fhcore.wasm": WASM_MODULE + b"!"}), "fhcore.wasm is not"),
        (dict(npm={er.NOTICES: FILLED_NOTICES.encode()}), "not the Wasm workspace"),
        (
            dict(
                npm={
                    er.NOTICES: (
                        WASM_NOTICES + "  - license: X\n    text: NOT FOUND\n"
                    ).encode()
                }
            ),
            "NOT FOUND",
        ),
        (dict(jar={"META-INF/LICENSE": None}), "no META-INF/LICENSE"),
        (
            dict(jar={er.JAR_PACKAGE + "FhcoreModule.meta": None}),
            "no io/github/fairbioheaders/core/FhcoreModule.meta",
        ),
        (dict(jar={er.JAR_PACKAGE + "fhcore.wasm": b"other"}), "fhcore.wasm is not"),
        (dict(module=b"not wasm"), "not a Wasm 1.0 module"),
        (
            dict(jar={er.JAR_PACKAGE + er.JAR_MODULE_SHA: b"0" * 64 + b"\n"}),
            "translated from another module",
        ),
        (
            dict(jar={er.JAR_PACKAGE + er.JAR_MODULE_SHA: None}),
            "no io/github/fairbioheaders/core/FhcoreModule.wasm.sha256",
        ),
        (
            dict(jar={"META-INF/MANIFEST.MF": b"Manifest-Version: 1.0\r\n"}),
            "Automatic-Module-Name is None",
        ),
        (
            dict(
                npm={
                    "package.json": b'{"name": "@fair-bioheaders/core", "version": "0.1.0", "license": "MPL-2.0", "exports": {".": "./index.js"}}'
                }
            ),
            "does not export ./fhcore.wasm",
        ),
        (
            dict(pom=wasm_pom("0.1.0", "  <build><plugins/></build>\n")),
            "a <build> section",
        ),
        (
            dict(
                pom=wasm_pom("0.1.0", "  <version.x>${chicory.version}</version.x>\n")
            ),
            "unresolved",
        ),
        (dict(pom=wasm_pom("0.1.0", "  <scope>test</scope>\n")), "test dependencies"),
        (dict(pom=wasm_pom("0.1.0").replace("<scm>x</scm>", "")), "has no <scm>"),
    ],
)
def test_check_wasm_refuses(tmp_path, change, message):
    with pytest.raises(er.CheckError, match=message):
        er.check_wasm(make_wasm(tmp_path / "w", **change), "0.1.0")


def test_check_wasm_refuses_extra_files_and_wrong_pom(tmp_path):
    w = make_wasm(tmp_path / "w")
    (w / "notes.txt").write_text("x")
    with pytest.raises(er.CheckError, match="unexpected files: notes.txt"):
        er.check_wasm(w, "0.1.0")
    (w / "notes.txt").unlink()
    pom = w / f"{er.MAVEN_ARTIFACT}-0.1.0.pom"
    pom.write_text(pom.read_text().replace("<version>0.1.0<", "<version>0.2.0<"))
    with pytest.raises(er.CheckError, match="does not declare version 0.1.0"):
        er.check_wasm(w, "0.1.0")


def make_maven_signed(
    directory, version="0.1.0", asc=b"-----BEGIN PGP SIGNATURE-----\nx\n"
):
    """The four Maven files, each with a (fake armored) .asc."""
    make_wasm(directory, version)
    for name in er.maven_files(version):
        (directory / f"{name}.asc").write_bytes(asc)
    for name in er.wasm_files(version):
        if name not in er.maven_files(version):
            (directory / name).unlink()
    return directory


def test_maven_bundle_layout_and_checksums(tmp_path, capsys):
    src = make_maven_signed(tmp_path / "m")
    out = tmp_path / "bundle.zip"
    names = er.maven_bundle(src, "0.1.0", out)
    base = "io/github/fair-bioheaders/fair-bioheaders-core-wasm/0.1.0/"
    assert len(names) == 16 and all(n.startswith(base) for n in names)
    with zipfile.ZipFile(out) as archive:
        assert sorted(archive.namelist()) == names
        pom = f"{er.MAVEN_ARTIFACT}-0.1.0.pom"
        data = archive.read(base + pom)
        assert data == (src / pom).read_bytes()
        assert archive.read(base + pom + ".sha1").decode() == (
            hashlib.sha1(data).hexdigest() + "\n"
        )
        assert archive.read(base + pom + ".md5").decode() == (
            hashlib.md5(data).hexdigest() + "\n"
        )
        assert base + pom + ".asc.md5" not in names
    again = tmp_path / "again.zip"
    er.maven_bundle(src, "0.1.0", again)
    assert again.read_bytes() == out.read_bytes()
    assert (
        er.main(
            [
                "maven-bundle",
                str(src),
                "--version",
                "0.1.0",
                "--out",
                str(tmp_path / "cli.zip"),
            ]
        )
        == 0
    )
    assert len(capsys.readouterr().out.split()) == 16


@pytest.mark.parametrize(
    "change, message",
    [
        (
            lambda d: (d / "fair-bioheaders-core-wasm-0.1.0.jar.asc").unlink(),
            "missing files",
        ),
        (lambda d: (d / "stray.txt").write_text("x"), "unexpected files"),
        (lambda d: (d / "fhcore-0.1.0.wasm").write_bytes(b"\0asm"), "unexpected files"),
        (
            lambda d: (d / "fair-bioheaders-core-wasm-0.1.0.pom.asc").write_bytes(
                b"junk"
            ),
            "armored",
        ),
        (
            lambda d: (d / "fair-bioheaders-core-wasm-0.1.0.pom.asc").write_bytes(b""),
            "empty",
        ),
        (
            lambda d: (d / "fair-bioheaders-core-wasm-0.1.0.md5").write_text("x"),
            "unexpected files",
        ),
    ],
)
def test_maven_bundle_refuses(tmp_path, change, message):
    src = make_maven_signed(tmp_path / "m")
    change(src)
    with pytest.raises(er.CheckError, match=message):
        er.maven_bundle(src, "0.1.0", tmp_path / "b.zip")
    assert not (tmp_path / "b.zip").exists()


def test_maven_bundle_refuses_bad_version_and_output(tmp_path):
    src = make_maven_signed(tmp_path / "m")
    with pytest.raises(er.CheckError, match="not X.Y.Z"):
        er.maven_bundle(src, "0.1.0-SNAPSHOT", tmp_path / "b.zip")
    with pytest.raises(er.CheckError, match="not X.Y.Z"):
        er.maven_bundle(src, "0.1", tmp_path / "b.zip")
    with pytest.raises(er.CheckError, match="input directory"):
        er.maven_bundle(src, "0.1.0", src / "b.zip")
    existing = tmp_path / "b.zip"
    existing.write_text("x")
    with pytest.raises(er.CheckError, match="already exists"):
        er.maven_bundle(src, "0.1.0", existing)


def test_maven_bundle_refuses_symlinks_directories_and_dangling_out(tmp_path):
    src = make_maven_signed(tmp_path / "m")
    jar = src / "fair-bioheaders-core-wasm-0.1.0.jar"
    real = tmp_path / "real.jar"
    jar.rename(real)
    jar.symlink_to(real)
    with pytest.raises(er.CheckError, match="not a regular file"):
        er.maven_bundle(src, "0.1.0", tmp_path / "b.zip")
    jar.unlink()
    jar.mkdir()
    with pytest.raises(er.CheckError, match="not a regular file"):
        er.maven_bundle(src, "0.1.0", tmp_path / "b.zip")
    jar.rmdir()
    real.rename(jar)
    target = tmp_path / "victim"
    dangling = tmp_path / "out.zip"
    dangling.symlink_to(target)
    with pytest.raises(er.CheckError, match="already exists"):
        er.maven_bundle(src, "0.1.0", dangling)
    assert not target.exists()


def test_check_dist_with_wasm(tmp_path, capsys):
    dist = make_dist(tmp_path / "dist")
    with pytest.raises(er.CheckError, match="missing files: fair-bioheaders-core"):
        er.check_dist(dist, "0.1.0", wasm=True)
    make_wasm(dist)
    with pytest.raises(er.CheckError, match="unexpected files: fair-bioheaders-core"):
        er.check_dist(dist, "0.1.0")
    names = er.check_dist(dist, "0.1.0", wasm=True)
    assert names == sorted(er.expected_files("0.1.0") + er.wasm_files("0.1.0"))
    assert er.main(["check-dist", str(dist), "--version", "0.1.0", "--wasm"]) == 0
    assert (
        er.main(["check-wasm", str(make_wasm(tmp_path / "w")), "--version", "0.1.0"])
        == 0
    )
    (dist / "fhcore-0.1.0.wasm").write_bytes(b"x")
    assert er.main(["check-dist", str(dist), "--version", "0.1.0", "--wasm"]) == 1
    assert "not a Wasm 1.0 module" in capsys.readouterr().err


def test_repository_wasm_notices_are_complete():
    """The committed Wasm notices are the Wasm workspace's, with every text
    filled (wasm.yml regenerates and compares them)."""
    notices = (er.ROOT / "crates" / er.WASM_ROOT_NAME / er.NOTICES).read_text(
        encoding="utf-8"
    )
    assert not er.notices_problems("Wasm notices", notices)
