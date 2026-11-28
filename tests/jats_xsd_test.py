# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Offline JATS 1.4 Archiving validation of the accepted NPP fragment (spec #308).

Reproduces scripts/check_jats_1_4.py end-to-end: vendored XSD closure (see NOTICE.md for per-group provenance)
closure (manifest-hashed), wrapped-context positives, registered accepted-golden
defects (kwd/@specific-use and <date> child order - both corrected in
specification PR #309, to be re-pinned + flipped in a follow-up here), misuse
negatives, and corrected-copy controls. Passing wrapped fragments validates the
ELEMENTS against the pinned Archiving 1.4 target only: it is not full-article
validity, not validity against other JATS packages or versions, and not
production venue/Janeway compatibility (Q3b).
"""

import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

import pytest

xmlschema = pytest.importorskip("xmlschema")  # dev dependency; script runs offline

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "check_jats_1_4.py"
DATA = ROOT / "tests" / "data" / "jats14"


def test_schema_closure_manifest_hashes():
    manifest = json.loads((DATA / "schema-manifest.json").read_text())
    assert len(manifest["files"]) == 35
    for rel, pin in manifest["files"].items():
        actual = hashlib.sha256((DATA / "xsd" / rel).read_bytes()).hexdigest()
        assert actual == pin["sha256"], rel


def test_accepted_fragment_is_the_pinned_draft2_bytes():
    # the validation input is the ACCEPTED fixture bytes, defects included:
    # it must not have been quietly edited here
    provenance_path = ROOT / "bioheaders" / "npp_profile" / "provenance.json"
    provenance = json.loads(provenance_path.read_text(encoding="utf-8"))
    expected = provenance["files"]["tests/data/npp/output-jats.xml"]["sha256"]
    actual = hashlib.sha256((DATA / "accepted-fragment.xml").read_bytes()).hexdigest()
    assert actual == expected


def test_full_validation_table_offline():
    done = subprocess.run(
        [sys.executable, str(SCRIPT)], capture_output=True, text=True, cwd=ROOT
    )
    assert done.returncode == 0, done.stdout + done.stderr
    assert "OK: JATS 1.4 Archiving offline validation" in done.stdout


def test_notice_present():
    notice = (DATA / "NOTICE.md").read_text()
    assert "public domain" in notice.lower() and "jats.nlm.nih.gov" in notice


FENCE_RE = re.compile(r"```text\n(.*?)```", re.S)
_QUOTED_SOURCES = (
    "xsd/standard-modules/mathml2/mathml2.xsd",
    "xsd/standard-modules/mathml2/common/common-attribs.xsd",
    "xsd/standard-modules/xlink.xsd",
    "xsd/standard-modules/xml.xsd",
    "xsd/JATS-archivearticle1-4.xsd",
    "xsd/JATS-archivearticle1-4-elements.xsd",
    "xsd/standard-modules/module-ali.xsd",
)


def _fences(notice_bytes: bytes):
    return [
        m.group(1).rstrip(b"\n")
        for m in re.finditer(rb"```text\n(.*?)```", notice_bytes, re.S)
    ]


def _unfenced(notice_bytes: bytes, fences):
    rest = notice_bytes
    for f in fences:
        i = rest.find(f)
        if i >= 0:
            rest = rest[:i] + rest[i + len(f) :]
    return rest


def test_every_notice_fenced_quote_is_verbatim_source_bytes():
    """Review #223 v5: fidelity is enforced on the FENCES, not the prose.

    Every ```text block in NOTICE.md must appear byte-for-byte (read_bytes,
    no newline normalization, no whitespace tolerance) inside at least one of
    the cited vendored source files. Leading spaces, character references and
    trailing spaces are all load-bearing.
    """
    notice = (DATA / "NOTICE.md").read_bytes()
    fences = _fences(notice)
    assert fences, "NOTICE.md must contain the fenced source quotations"
    sources = [(rel, (DATA / rel).read_bytes()) for rel in _QUOTED_SOURCES]
    for fence in fences:
        assert any(fence in blob for _rel, blob in sources), (
            "NOTICE quotation drifted from the stored bytes "
            f"(whitespace/character-reference change?): {fence[:60]!r}..."
        )


def test_guard_rejects_whitespace_mutations():
    """The guard test itself must fail on de-indentation, reflow and
    trailing-space stripping - verified on mutated copies, not assumed."""
    notice = (DATA / "NOTICE.md").read_bytes()
    fences = _fences(notice)
    assert fences
    original = fences[0]

    def mutates():
        yield b"".join(
            (line[2:] if line.startswith(b"  ") else line)
            for line in original.splitlines(True)
        )  # de-indent
        yield b" ".join(original.split())  # reflow
        yield original + b"XX"  # trailing drift

    for mutated in mutates():
        broken = notice.replace(original, mutated, 1)
        bad = [
            f
            for f in _fences(broken)
            if not any(f in (DATA / rel).read_bytes() for rel in _QUOTED_SOURCES)
        ]
        assert bad, "mutation silently accepted by the fidelity guard"
