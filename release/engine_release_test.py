# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Release checks for the engine distribution (release/engine_release.py, specs/007)."""

import importlib.util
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


def make_root(tmp_path, version="0.1.0", bundles=None, changelog=True):
    (tmp_path / "Cargo.toml").write_text(
        CARGO.format(version=version, bundles=bundles or version)
    )
    (tmp_path / "crates").mkdir()
    if changelog:
        (tmp_path / "crates" / "CHANGELOG.md").write_text(
            "# Core\n\n## 0.2.0\n\nLater.\n\n## 0.1.0\n\nFirst release.\n- item\n\n## 0.0.9\n\nOld.\n"
        )
    return tmp_path


def make_wheel(path, name="fair-bioheaders-tools", version="0.1.0"):
    stem = path.name.split("-")[0]
    with zipfile.ZipFile(path, "w") as wheel:
        wheel.writestr(
            f"{stem}-{version}.dist-info/METADATA",
            f"Metadata-Version: 2.4\nName: {name}\nVersion: {version}\n\nReadme\n",
        )


def make_dist(directory, version="0.1.0"):
    directory.mkdir(exist_ok=True)
    for name in er.expected_files(version):
        if name.endswith(".whl"):
            make_wheel(directory / name, version=version)
        else:
            (directory / name).write_bytes(b"sdist")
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


def test_preflight_refuses_missing_changelog_entry(tmp_path):
    root = make_root(tmp_path)
    (root / "crates" / "CHANGELOG.md").write_text("# Core\n\n## 0.0.9\n\nOld.\n")
    with pytest.raises(er.CheckError, match="no '## 0.1.0' entry"):
        er.preflight("core-v0.1.0", root)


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
