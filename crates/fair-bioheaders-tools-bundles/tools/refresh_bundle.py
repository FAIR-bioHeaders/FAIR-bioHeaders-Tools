#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Regenerate data/bundle.json and data/schemas/.

Two sources:

``--spec CHECKOUT --release vX.Y.Z`` (specs/020) adds a release row, or
refreshes a prepared one, from a FAIR-bioHeaders-Specification checkout. With
the release tag present (and naming the same commit in the canonical
repository, whose ``schemas/versions.json`` no longer lists it as
``preRelease``) the row is released; otherwise the checked-out commit must
prepare it (``preRelease``) and the row is recorded under ``prepared`` with that
commit (engine releases refuse such a bundle). Every byte is read from the
commit with ``git show``, never from the working tree. It verifies every
already-bundled released file against its tag, reuses a bundled file whose
bytes are identical (relabelling prepared bytes a tag now carries), makes the
newest tagged release the bundle's ``currentRelease``, ``current`` and
``specCommit`` (a prepared one leaves them alone), rewrites
the ``contracts`` table (file -> header type and contract version) and writes
nothing unless every check passes.

``--toolkit`` (the original source) copies the in-repository toolkit 0.13.1
bundle (bioheaders/schemas/bundled.json, pins.json). It refuses to run once the
bundle holds a release the toolkit does not, because it would drop it.

A maintenance helper, not an acceptance check: the Rust tests
(crates/fair-bioheaders-tools/tests/bundle_integrity.rs) verify every file
against the digests recorded here. Run from the repository root, for example:
python3 crates/fair-bioheaders-tools-bundles/tools/refresh_bundle.py \
    --spec ../FAIR-bioHeaders-Specification --release v1.0.0
"""

import argparse
import hashlib
import json
import re
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
TOOLKIT = ROOT / "bioheaders"
DATA = ROOT / "crates" / "fair-bioheaders-tools-bundles" / "data"


def toolkit():
    existing = json.loads((DATA / "bundle.json").read_text())
    if "prepared" in existing or "contracts" in existing:
        # Written only by --spec: the toolkit copy would drop those releases.
        raise SystemExit(
            "the bundle holds releases added with --spec, which the toolkit bundle "
            "lacks; refresh with --spec instead"
        )
    bundled = json.loads((TOOLKIT / "schemas" / "bundled.json").read_text())
    pins = json.loads((TOOLKIT / "pins.json").read_text())
    by_local = {}
    for row in pins["references"]:
        by_local.setdefault(row.get("local"), row)

    schema_dir = TOOLKIT / "schemas"
    by_digest = {
        hashlib.sha256(f.read_bytes()).hexdigest(): f.name
        for f in sorted(schema_dir.glob("*.json"))
    }

    def name(path):
        # Current copies (bioheaders/fhr_schema.json, ...) are byte-identical to
        # a versioned file under schemas/; name them by that file.
        source = TOOLKIT / path
        return by_digest[hashlib.sha256(source.read_bytes()).hexdigest()]

    extra = sorted(set(existing["releases"]) - set(bundled["releases"]))
    if extra:
        raise SystemExit(
            f"the bundle holds {', '.join(extra)}, which the toolkit bundle lacks; "
            "refresh those with --spec instead"
        )
    used = set()
    current = {kind: name(path) for kind, path in bundled["current"]["files"].items()}
    releases = {
        tag: {kind: name(p) for kind, p in row.items()}
        for tag, row in bundled["releases"].items()
    }
    used.update(current.values())
    for row in releases.values():
        used.update(row.values())
    drafts = {}
    for kind, entry in bundled.get("drafts", {}).items():
        if "file" not in entry:
            continue  # FHGM model drafts: model layer, outside the Phase 1 engine.
        drafts[kind] = {
            k: v
            for k, v in entry.items()
            if k
            in (
                "status",
                "schemaVersion",
                "citation",
                "revision",
                "sha256",
                "retrieved",
            )
        }
        drafts[kind]["file"] = name(entry["file"])
        used.add(drafts[kind]["file"])
    files = {}
    (DATA / "schemas").mkdir(parents=True, exist_ok=True)
    for file_name in sorted(used):
        source = TOOLKIT / "schemas" / file_name
        raw = source.read_bytes()
        shutil.copyfile(source, DATA / "schemas" / file_name)
        pin = by_local.get(f"bioheaders/schemas/{file_name}") or {}
        files[file_name] = {
            "sha256": hashlib.sha256(raw).hexdigest(),
            "bytes": len(raw),
            "repository": pin.get("repository"),
            "revision": pin.get("revision"),
            "commit": pin.get("commit"),
            "path": pin.get("path"),
            "label": pin.get("label"),
        }
    publication = bundled.get("publication", {})
    bundle = {
        "bundleVersion": 1,
        "note": "Digest-pinned schema bytes and the V1-V7 selection table, copied from the "
        "FAIR-bioHeaders toolkit 0.13.1 bundle (bioheaders/schemas/bundled.json, pins.json). "
        "Regenerate with tools/refresh_bundle.py; never edit schema bytes by hand.",
        "currentRelease": bundled["current"]["release"],
        "specCommit": publication.get(bundled["current"]["release"], {}).get("commit"),
        "current": current,
        "releases": releases,
        "drafts": drafts,
        "files": files,
    }
    (DATA / "bundle.json").write_text(json.dumps(bundle, indent=2) + "\n")


#: The canonical Specification repository: a release tag must exist there.
CANONICAL = "https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification.git"
SPEC_REPOSITORY = "FAIR-bioHeaders/FAIR-bioHeaders-Specification"
RELEASE_RE = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def git(checkout, *args, binary=False):
    """Run git in ``checkout`` and return its standard output.

    Replacement refs (``refs/replace``) are ignored, so the bytes read are the
    ones the commit names.
    """
    out = subprocess.run(
        ["git", "--no-replace-objects", "-C", str(checkout), *args],
        check=True,
        capture_output=True,
    ).stdout
    return out if binary else out.decode().strip()


def tag_commit(checkout, tag):
    """The commit a tag names in ``checkout``, or None when it has no such tag."""
    try:
        return git(
            checkout, "rev-parse", "--verify", "--quiet", f"refs/tags/{tag}^{{commit}}"
        )
    except subprocess.CalledProcessError:
        return None


def upstream_tag_commit(tag, remote=CANONICAL):
    """The commit ``tag`` names in the canonical repository, or None."""
    out = subprocess.run(
        [
            "git",
            "ls-remote",
            "--tags",
            remote,
            f"refs/tags/{tag}",
            f"refs/tags/{tag}^{{}}",
        ],
        check=True,
        capture_output=True,
    ).stdout.decode()
    refs = dict(reversed(line.split("\t")) for line in out.splitlines() if line)
    # An annotated tag's peeled line (^{}) names the commit; a light tag's own line does.
    return refs.get(f"refs/tags/{tag}^{{}}") or refs.get(f"refs/tags/{tag}")


def version_key(release):
    return tuple(int(part) for part in release[1:].split("."))


def ordered(bundle):
    """The manifest with its keys in a fixed order (absent keys left out)."""
    keys = (
        "bundleVersion",
        "note",
        "currentRelease",
        "specCommit",
        "current",
        "releases",
        "prepared",
        "contracts",
        "drafts",
        "files",
    )
    return {k: bundle[k] for k in keys if k in bundle}


NOTE = (
    "Digest-pinned schema bytes and the V1-V7 selection table. Releases up to v0.8.0 were "
    "copied from the FAIR-bioHeaders toolkit 0.13.1 bundle (bioheaders/schemas/bundled.json, "
    "pins.json); later releases from the Specification (tools/refresh_bundle.py --spec). "
    "'prepared' names releases read from an untagged Specification commit (specs/020). "
    "Regenerate with tools/refresh_bundle.py; never edit schema bytes by hand."
)


def spec(checkout, release, data=DATA, upstream=upstream_tag_commit):
    """Add or refresh ``release`` from a Specification checkout (see the module
    docstring). Every byte comes from a commit (``git show``), never from the
    working tree, and nothing is written until every check has passed."""
    if not RELEASE_RE.fullmatch(release):
        raise SystemExit(f"--release {release!r} is not vMAJOR.MINOR.PATCH")
    checkout = Path(checkout).resolve()
    bundle = json.loads((data / "bundle.json").read_text())
    files = bundle["files"]
    prepared = dict(bundle.get("prepared", {}))
    if release in bundle["releases"] and release not in prepared:
        raise SystemExit(
            f"{release} is already bundled as a released row; --spec adds a new release "
            "or refreshes a prepared one (released bytes are verified, never replaced)"
        )

    tagged = tag_commit(checkout, release)
    if tagged:
        remote = upstream(release)
        if remote != tagged:
            raise SystemExit(
                f"tag {release} is {tagged} in {checkout} but "
                f"{remote or 'absent'} in {CANONICAL}; refusing a local or moved tag"
            )
        commit, revision = tagged, release
    else:
        remote = upstream(release)
        if remote:
            raise SystemExit(
                f"{checkout} has no tag {release} but {CANONICAL} tags it at {remote}; "
                "fetch tags (git fetch --tags) and refresh from the tag"
            )
        commit = git(checkout, "rev-parse", "HEAD^{commit}")
        revision = commit

    def read(path):
        return git(checkout, "show", f"{commit}:{path}", binary=True)

    versions = json.loads(read("schemas/versions.json"))
    if tagged and versions.get("preRelease") == release:
        raise SystemExit(
            f"schemas/versions.json at tag {release} still prepares it (preRelease); "
            "a release tag must clear preRelease"
        )
    if not tagged and versions.get("preRelease") != release:
        raise SystemExit(
            f"{checkout} has no tag {release} and {commit} does not prepare it "
            f"(schemas/versions.json preRelease is {versions.get('preRelease')!r})"
        )
    row = versions["releases"].get(release)
    if not row:
        raise SystemExit(
            f"schemas/versions.json at {revision} has no release {release}"
        )

    # Every released file already bundled must still match its tag.
    for file_name, entry in files.items():
        if (
            entry.get("label") != "released"
            or entry.get("repository") != SPEC_REPOSITORY
        ):
            continue
        source = tag_commit(checkout, entry["revision"])
        if source is None:
            raise SystemExit(f"{checkout} lacks tag {entry['revision']} ({file_name})")
        raw = git(checkout, "show", f"{source}:{entry['path']}", binary=True)
        if hashlib.sha256(raw).hexdigest() != entry["sha256"]:
            raise SystemExit(
                f"{file_name} differs from {entry['revision']}:{entry['path']}"
            )

    # Plan every change before writing anything.
    label = "released" if tagged else "prepared"
    files = {name: dict(entry) for name, entry in files.items()}
    by_digest = {entry["sha256"]: name for name, entry in files.items()}
    writes = {}
    new_row = {}
    for kind, version in row.items():
        path = versions["files"][kind]
        raw = read(path)
        digest = hashlib.sha256(raw).hexdigest()
        name = by_digest.get(digest)
        source = {
            "repository": SPEC_REPOSITORY,
            "revision": revision,
            "commit": commit,
            "path": path,
            "label": label,
        }
        if name is None:
            name = f"{kind.lower()}-{version}.json"
            if name in files and files[name].get("label") != "prepared":
                raise SystemExit(
                    f"{name} is {files[name].get('label')} with other bytes; refusing to replace it"
                )
            writes[name] = raw
            files[name] = {"sha256": digest, "bytes": len(raw)} | source
        elif files[name].get("label") == "prepared":
            # Prepared bytes now carried by this release (the tag refresh of
            # an unchanged prepared release): they take this source.
            files[name] |= source
        new_row[kind] = name
    releases = dict(bundle["releases"])
    releases[release] = new_row
    prepared.pop(release, None)
    if not tagged:
        prepared[release] = {"commit": commit}
    if tagged and version_key(release) >= version_key(bundle["currentRelease"]):
        # The newest tagged release is the bundle's own current one, and its
        # commit is the ``spec_commit`` every report names. (Which release a
        # reader treats as current is its profile's ``currentRelease``.)
        bundle |= {
            "currentRelease": release,
            "specCommit": commit,
            "current": dict(new_row),
        }
    # A prepared file no row names any more (its bytes changed) is dropped.
    named = {f for r in releases.values() for f in r.values()}
    named |= {d["file"] for d in bundle.get("drafts", {}).values()}
    named |= set(bundle["current"].values())
    removals = [
        name
        for name in sorted(files)
        if name not in named and files[name]["label"] == "prepared"
    ]
    for name in removals:
        del files[name]
    prepared_files = {
        f
        for tag in prepared
        for f in releases[tag].values()
        if files[f]["label"] == "prepared"
    }
    stray = sorted(
        n
        for n, e in files.items()
        if e["label"] == "prepared" and n not in prepared_files
    )
    if stray:
        raise SystemExit(
            f"files labelled prepared outside every prepared release: {stray}"
        )

    contracts = {}
    for tag, kinds in releases.items():
        source = versions["releases"].get(tag, {})
        for kind, name in kinds.items():
            if kind not in source:
                raise SystemExit(f"schemas/versions.json lacks {tag} {kind}")
            entry = {"type": kind, "version": str(source[kind])}
            if contracts.setdefault(name, entry) != entry:
                raise SystemExit(f"{name} has two contract versions")

    bundle["releases"] = releases
    if prepared:
        bundle["prepared"] = prepared
    else:
        bundle.pop("prepared", None)
    bundle["contracts"] = dict(sorted(contracts.items()))
    bundle["files"] = dict(sorted(files.items()))
    bundle["note"] = NOTE
    for name, raw in writes.items():
        (data / "schemas" / name).write_bytes(raw)
    for name in removals:
        (data / "schemas" / name).unlink(missing_ok=True)
    (data / "bundle.json").write_text(json.dumps(ordered(bundle), indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument(
        "--spec", metavar="CHECKOUT", help="a FAIR-bioHeaders-Specification checkout"
    )
    source.add_argument(
        "--toolkit", action="store_true", help="the in-repository toolkit bundle"
    )
    parser.add_argument(
        "--release", help="with --spec: the release to add or refresh (vX.Y.Z)"
    )
    args = parser.parse_args()
    if args.spec:
        if not args.release:
            parser.error("--spec needs --release")
        spec(args.spec, args.release)
    else:
        toolkit()


if __name__ == "__main__":
    main()
