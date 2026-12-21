#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Regenerate data/bundle.json and data/schemas/.

Two sources:

``--spec CHECKOUT --release vX.Y.Z`` (specs/020) adds or refreshes one release
row from a FAIR-bioHeaders-Specification checkout: from the release tag when
it exists, else from the checked-out commit when ``schemas/versions.json``
names the release as ``preRelease`` (a prepared release, recorded under
``prepared``; engine releases refuse such a bundle). It verifies every
already-bundled released file against its tag, reuses a bundled file whose
bytes are identical, and rewrites the ``contracts`` table (file -> header type
and contract version) from ``schemas/versions.json``.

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
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
TOOLKIT = ROOT / "bioheaders"
DATA = ROOT / "crates" / "fair-bioheaders-tools-bundles" / "data"


def toolkit():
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

    existing = json.loads((DATA / "bundle.json").read_text())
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


def git(checkout, *args, binary=False):
    """Run git in ``checkout`` and return its standard output."""
    out = subprocess.run(
        ["git", "-C", str(checkout), *args], check=True, capture_output=True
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


def spec(checkout, release):
    checkout = Path(checkout).resolve()
    bundle = json.loads((DATA / "bundle.json").read_text())
    files = bundle["files"]
    tagged = tag_commit(checkout, release)
    if tagged:
        commit, revision = tagged, release
        versions = json.loads(git(checkout, "show", f"{tagged}:schemas/versions.json"))

        def read(path):
            return git(checkout, "show", f"{tagged}:{path}", binary=True)

    else:
        versions = json.loads((checkout / "schemas" / "versions.json").read_text())
        if versions.get("preRelease") != release:
            raise SystemExit(
                f"{checkout} has no tag {release} and does not prepare it "
                f"(schemas/versions.json preRelease is {versions.get('preRelease')!r})"
            )
        if git(checkout, "status", "--porcelain", "--untracked-files=no"):
            raise SystemExit(f"{checkout} has uncommitted changes")
        commit = git(checkout, "rev-parse", "HEAD")
        revision = commit

        def read(path):
            return (checkout / path).read_bytes()

    row = versions["releases"].get(release)
    if not row:
        raise SystemExit(f"schemas/versions.json has no release {release}")

    # Every released file already bundled must still match its tag.
    for file_name, entry in files.items():
        if entry.get("label") != "released":
            continue
        if entry.get("repository") != "FAIR-bioHeaders/FAIR-bioHeaders-Specification":
            continue
        source = tag_commit(checkout, entry["revision"])
        if source is None:
            raise SystemExit(f"{checkout} lacks tag {entry['revision']} ({file_name})")
        raw = git(checkout, "show", f"{source}:{entry['path']}", binary=True)
        if hashlib.sha256(raw).hexdigest() != entry["sha256"]:
            raise SystemExit(
                f"{file_name} differs from {entry['revision']}:{entry['path']}"
            )

    by_digest = {entry["sha256"]: name for name, entry in files.items()}
    label = "released" if tagged else "prepared"
    new_row = {}
    for kind, version in row.items():
        path = versions["files"][kind]
        raw = read(path)
        digest = hashlib.sha256(raw).hexdigest()
        name = by_digest.get(digest)
        if name is None:
            name = f"{kind.lower()}-{version}.json"
            if name in files and files[name].get("label") == "released":
                raise SystemExit(
                    f"{name} is released with other bytes; refusing to replace it"
                )
            (DATA / "schemas" / name).write_bytes(raw)
            files[name] = {
                "sha256": digest,
                "bytes": len(raw),
                "repository": "FAIR-bioHeaders/FAIR-bioHeaders-Specification",
                "revision": revision,
                "commit": commit,
                "path": path,
                "label": label,
            }
        new_row[kind] = name
    # A prepared file the new row no longer names (bytes changed) is dropped.
    named = {f for r in bundle["releases"].values() for f in r.values()}
    named |= set(new_row.values()) | {
        d["file"] for d in bundle.get("drafts", {}).values()
    }
    named |= set(bundle["current"].values())
    for name in sorted(files):
        if name not in named and files[name].get("label") == "prepared":
            (DATA / "schemas" / name).unlink()
            del files[name]
    bundle["releases"][release] = new_row
    prepared = bundle.get("prepared", {})
    prepared.pop(release, None)
    if not tagged:
        prepared[release] = {"commit": commit}
    if prepared:
        bundle["prepared"] = prepared
    else:
        bundle.pop("prepared", None)

    contracts = {}
    for tag, kinds in bundle["releases"].items():
        source = versions["releases"].get(tag, {})
        for kind, name in kinds.items():
            if kind not in source:
                raise SystemExit(f"schemas/versions.json lacks {tag} {kind}")
            entry = {"type": kind, "version": str(source[kind])}
            if contracts.setdefault(name, entry) != entry:
                raise SystemExit(f"{name} has two contract versions")
    bundle["contracts"] = dict(sorted(contracts.items()))
    bundle["files"] = dict(sorted(files.items()))
    bundle["note"] = (
        "Digest-pinned schema bytes and the V1-V7 selection table. Releases up to v0.8.0 were "
        "copied from the FAIR-bioHeaders toolkit 0.13.1 bundle (bioheaders/schemas/bundled.json, "
        "pins.json); later releases from the Specification (tools/refresh_bundle.py --spec). "
        "'prepared' names releases read from an untagged Specification commit (specs/020). "
        "Regenerate with tools/refresh_bundle.py; never edit schema bytes by hand."
    )
    (DATA / "bundle.json").write_text(json.dumps(ordered(bundle), indent=2) + "\n")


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
