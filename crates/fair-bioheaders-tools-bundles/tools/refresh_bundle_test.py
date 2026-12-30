# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Tests for refresh_bundle.py --spec (specs/020 P1) on a throwaway
Specification repository and bundle directory."""

import hashlib
import importlib.util
import json
import subprocess
from pathlib import Path

import pytest

SPEC = importlib.util.spec_from_file_location(
    "refresh_bundle", Path(__file__).with_name("refresh_bundle.py")
)
rb = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rb)


def git(repo, *args):
    return subprocess.run(
        ["git", "-C", str(repo), *args], check=True, capture_output=True, text=True
    ).stdout.strip()


def commit_spec(repo, fhr, releases, pre_release):
    (repo / "schemas").mkdir(exist_ok=True)
    (repo / "fhr.json").write_text(fhr)
    versions = {
        "current": max(releases),
        "preRelease": pre_release,
        "files": {"FHR": "fhr.json"},
        "releases": releases,
    }
    (repo / "schemas" / "versions.json").write_text(json.dumps(versions))
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "-m", "spec")
    return git(repo, "rev-parse", "HEAD")


@pytest.fixture
def spec_repo(tmp_path):
    repo = tmp_path / "spec"
    repo.mkdir()
    git(repo, "init", "-q")
    git(repo, "config", "user.email", "t@example.org")
    git(repo, "config", "user.name", "t")
    commit_spec(repo, '{"v": 2}', {"v0.1.0": {"FHR": "2.0"}}, None)
    git(repo, "tag", "v0.1.0")
    return repo


@pytest.fixture
def data(tmp_path, spec_repo):
    data = tmp_path / "data"
    (data / "schemas").mkdir(parents=True)
    raw = b'{"v": 2}'
    (data / "schemas" / "fhr-2.0.json").write_bytes(raw)
    bundle = {
        "bundleVersion": 1,
        "currentRelease": "v0.1.0",
        "specCommit": git(spec_repo, "rev-parse", "v0.1.0"),
        "current": {"FHR": "fhr-2.0.json"},
        "releases": {"v0.1.0": {"FHR": "fhr-2.0.json"}},
        "drafts": {},
        "files": {
            "fhr-2.0.json": {
                "sha256": hashlib.sha256(raw).hexdigest(),
                "bytes": len(raw),
                "repository": rb.SPEC_REPOSITORY,
                "revision": "v0.1.0",
                "commit": git(spec_repo, "rev-parse", "v0.1.0"),
                "path": "fhr.json",
                "label": "released",
            }
        },
    }
    (data / "bundle.json").write_text(json.dumps(bundle))
    return data


def releases_v2():
    return {"v0.1.0": {"FHR": "2.0"}, "v1.0.0": {"FHR": "3.0"}}


def load(data):
    return json.loads((data / "bundle.json").read_text())


def no_upstream(tag):
    return None


def prepare(spec_repo, data):
    commit = commit_spec(spec_repo, '{"v": 3}', releases_v2(), "v1.0.0")
    rb.spec(spec_repo, "v1.0.0", data=data, upstream=no_upstream)
    return commit


def test_prepared_release_from_a_commit(spec_repo, data):
    commit = prepare(spec_repo, data)
    bundle = load(data)
    assert bundle["prepared"] == {"v1.0.0": {"commit": commit}}
    # A prepared release is not the bundle's current one yet.
    assert bundle["currentRelease"] == "v0.1.0"
    assert bundle["specCommit"] == git(spec_repo, "rev-parse", "v0.1.0")
    assert bundle["releases"]["v1.0.0"] == {"FHR": "fhr-3.0.json"}
    entry = bundle["files"]["fhr-3.0.json"]
    assert (entry["label"], entry["revision"], entry["commit"]) == (
        "prepared",
        commit,
        commit,
    )
    assert bundle["contracts"]["fhr-3.0.json"] == {"type": "FHR", "version": "3.0"}
    assert (data / "schemas" / "fhr-3.0.json").read_bytes() == b'{"v": 3}'


def test_bytes_come_from_the_commit_not_the_working_tree(spec_repo, data):
    commit_spec(spec_repo, '{"v": 3}', releases_v2(), "v1.0.0")
    (spec_repo / "fhr.json").write_text('{"v": "edited"}')
    git(spec_repo, "update-index", "--assume-unchanged", "fhr.json")
    rb.spec(spec_repo, "v1.0.0", data=data, upstream=no_upstream)
    assert (data / "schemas" / "fhr-3.0.json").read_bytes() == b'{"v": 3}'


def test_tag_refresh_with_identical_bytes_relabels_them(spec_repo, data):
    prepare(spec_repo, data)
    tagged = commit_spec(spec_repo, '{"v": 3}', releases_v2(), None)
    git(spec_repo, "tag", "v1.0.0")
    rb.spec(spec_repo, "v1.0.0", data=data, upstream=lambda tag: tagged)
    bundle = load(data)
    assert "prepared" not in bundle
    entry = bundle["files"]["fhr-3.0.json"]
    assert (entry["label"], entry["revision"], entry["commit"]) == (
        "released",
        "v1.0.0",
        tagged,
    )
    assert not [n for n, e in bundle["files"].items() if e["label"] == "prepared"]
    assert (bundle["currentRelease"], bundle["specCommit"], bundle["current"]) == (
        "v1.0.0",
        tagged,
        {"FHR": "fhr-3.0.json"},
    )


def test_an_older_tagged_release_leaves_the_current_one(spec_repo, data):
    releases = {"v0.0.9": {"FHR": "1.0"}, "v0.1.0": {"FHR": "2.0"}}
    older = commit_spec(spec_repo, '{"v": 1}', releases, None)
    git(spec_repo, "tag", "v0.0.9")
    rb.spec(spec_repo, "v0.0.9", data=data, upstream=lambda tag: older)
    bundle = load(data)
    assert bundle["releases"]["v0.0.9"] == {"FHR": "fhr-1.0.json"}
    assert bundle["currentRelease"] == "v0.1.0"
    assert bundle["specCommit"] == git(spec_repo, "rev-parse", "v0.1.0")


def test_tag_refresh_with_changed_bytes_replaces_the_prepared_file(spec_repo, data):
    prepare(spec_repo, data)
    tagged = commit_spec(spec_repo, '{"v": "3 final"}', releases_v2(), None)
    git(spec_repo, "tag", "v1.0.0")
    rb.spec(spec_repo, "v1.0.0", data=data, upstream=lambda tag: tagged)
    bundle = load(data)
    assert bundle["files"]["fhr-3.0.json"]["label"] == "released"
    assert (data / "schemas" / "fhr-3.0.json").read_bytes() == b'{"v": "3 final"}'


def test_a_local_tag_absent_upstream_is_refused(spec_repo, data):
    prepare(spec_repo, data)
    commit_spec(spec_repo, '{"v": 3}', releases_v2(), None)
    git(spec_repo, "tag", "v1.0.0")
    before = (data / "bundle.json").read_text()
    with pytest.raises(SystemExit, match="refusing a local or moved tag"):
        rb.spec(spec_repo, "v1.0.0", data=data, upstream=no_upstream)
    assert (data / "bundle.json").read_text() == before


def test_an_untagged_checkout_of_a_tagged_release_is_refused(spec_repo, data):
    before = (data / "bundle.json").read_bytes()
    with pytest.raises(SystemExit, match="fetch tags"):
        rb.spec(spec_repo, "v1.0.0", data=data, upstream=lambda tag: "0" * 40)
    assert (data / "bundle.json").read_bytes() == before


def test_a_tag_that_still_prepares_the_release_is_refused(spec_repo, data):
    tagged = commit_spec(spec_repo, '{"v": 3}', releases_v2(), "v1.0.0")
    git(spec_repo, "tag", "v1.0.0")
    with pytest.raises(SystemExit, match="still prepares it"):
        rb.spec(spec_repo, "v1.0.0", data=data, upstream=lambda tag: tagged)
    assert "v1.0.0" not in load(data)["releases"]


def test_an_unprepared_commit_is_refused(spec_repo, data):
    commit_spec(spec_repo, '{"v": 3}', releases_v2(), None)
    with pytest.raises(SystemExit, match="does not prepare it"):
        rb.spec(spec_repo, "v1.0.0", data=data, upstream=no_upstream)


@pytest.mark.parametrize("release", ["1.0.0", "v1.0", "v01.0.0", "v1.0.0-rc1"])
def test_release_names_are_checked(spec_repo, data, release):
    with pytest.raises(SystemExit, match="not vMAJOR.MINOR.PATCH"):
        rb.spec(spec_repo, release, data=data, upstream=no_upstream)


def test_a_released_row_is_never_refreshed(spec_repo, data):
    with pytest.raises(SystemExit, match="already bundled as a released row"):
        rb.spec(spec_repo, "v0.1.0", data=data, upstream=no_upstream)


def test_a_released_file_that_differs_from_its_tag_stops_everything(spec_repo, data):
    commit_spec(spec_repo, '{"v": 3}', releases_v2(), "v1.0.0")
    bundle = load(data)
    bundle["files"]["fhr-2.0.json"]["sha256"] = "0" * 64
    (data / "bundle.json").write_text(json.dumps(bundle))
    with pytest.raises(SystemExit, match="differs from v0.1.0:fhr.json"):
        rb.spec(spec_repo, "v1.0.0", data=data, upstream=no_upstream)
    assert not (data / "schemas" / "fhr-3.0.json").exists()


def test_upstream_tag_commit_prefers_the_peeled_commit(monkeypatch):
    out = "aaaa\trefs/tags/v1.0.0\n" "bbbb\trefs/tags/v1.0.0^{}\n"

    class Done:
        stdout = out.encode()

    monkeypatch.setattr(rb.subprocess, "run", lambda *a, **k: Done)
    assert rb.upstream_tag_commit("v1.0.0") == "bbbb"
    Done.stdout = b"cccc\trefs/tags/v1.0.0\n"
    assert rb.upstream_tag_commit("v1.0.0") == "cccc"
    Done.stdout = b""
    assert rb.upstream_tag_commit("v1.0.0") is None
