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


_QUOTED_SOURCES = (
    "xsd/standard-modules/mathml2/mathml2.xsd",
    "xsd/standard-modules/mathml2/common/common-attribs.xsd",
    "xsd/standard-modules/xlink.xsd",
    "xsd/standard-modules/xml.xsd",
    "xsd/JATS-archivearticle1-4.xsd",
    "xsd/JATS-archivearticle1-4-elements.xsd",
    "xsd/standard-modules/module-ali.xsd",
)
_FENCE = b"```text\n"


def _expected_slices():
    """The three quotations NOTICE.md MUST contain, built from source bytes."""
    mathml = (DATA / "xsd/standard-modules/mathml2/mathml2.xsd").read_bytes()
    i = mathml.index(b"  Copyright &#251; 2002")
    copyright_slice = mathml[i : mathml.index(b"\n  -->", i)]
    j = mathml.index(b"  This is an XML Schema for MathML.")
    author_slice = mathml[j : mathml.index(b"\n  </xs:documentation>", j)]
    xlink = (DATA / "xsd/standard-modules/xlink.xsd").read_bytes()
    header_slice = xlink[
        xlink.index(b"<!-- METS XLink Schema") : xlink.index(b"<schema")
    ]
    header_slice = header_slice.rstrip(
        b"\n"
    )  # trailing blank lines are not part of the quote
    return [copyright_slice, author_slice, header_slice]


def _captured_fences(notice: bytes):
    """Fence bodies EXACTLY as stored: LF-only fence markers required, body
    captured verbatim INCLUDING its terminal newline before the closing fence."""
    assert (
        b"```text\r" not in notice
    ), "CRLF fence marker would hide a block from the guard"
    fences = []
    rest = notice
    while True:
        i = rest.find(_FENCE)
        if i < 0:
            break
        body = rest[i + len(_FENCE) :]
        j = body.find(b"```")
        assert j >= 0, "unclosed text fence"
        fences.append(body[:j])
        rest = body[j + 3 :]
    return fences


def test_notice_fences_are_the_exact_expected_source_slices():
    notice = (DATA / "NOTICE.md").read_bytes()
    fences = _captured_fences(notice)
    assert len(fences) == 3, f"expected exactly three quoted fences, got {len(fences)}"
    assert all(
        f.strip() for f in fences
    ), "empty/whitespace fence cannot certify fidelity"
    for want in _expected_slices():
        assert want + b"\n" in fences, (
            f"missing byte-exact fence for source slice {want[:48]!r}... "
            "(terminal newline is part of the contract)"
        )
    # and each fence still has to be a verbatim substring of a cited source
    sources = [(DATA / rel).read_bytes() for rel in _QUOTED_SOURCES]
    for f in fences:
        assert any(
            f.rstrip(b"\n") in blob for blob in sources
        ), f"unsourced fence {f[:40]!r}"


def _accepted(notice: bytes) -> bool:
    """The full acceptance predicate of test_notice_fences_are_the_exact_
    expected_source_slices, as a single function for mutation testing."""
    try:
        fences = _captured_fences(notice)
    except AssertionError:
        return False
    if len(fences) != 3 or not all(f.strip() for f in fences):
        return False
    if not all(s + b"\n" in fences for s in _expected_slices()):
        return False
    sources = [(DATA / rel).read_bytes() for rel in _QUOTED_SOURCES]
    return all(any(f.rstrip(b"\n") in blob for blob in sources) for f in fences)


def test_guard_rejects_mutation_classes():
    notice = (DATA / "NOTICE.md").read_bytes()
    assert _accepted(notice), "the shipped notice must satisfy the guard"
    want = _expected_slices()[0] + b"\n"
    mutations = {
        "removal into prose": notice.replace(want, b"", 1),
        "extra terminal newline": notice.replace(want, want + b"\n", 1),
        "terminal newline stripped": notice.replace(want, want[:-1] + b" ", 1),
        "empty fence added": notice + b"\n```text\n```\n",
        "CRLF fence marker": notice.replace(_FENCE, b"```text\r\n", 1),
        "de-indented quote": notice.replace(
            want,
            b"\n".join(
                ln[2:] if ln.startswith(b"  ") else ln for ln in want.splitlines()
            )
            + b"\n",
            1,
        ),
        "reflowed quote": notice.replace(want, b" ".join(want.split()) + b"\n", 1),
        "fourth unsourced fence": notice
        + b"\n```text\nnot from any vendored source\n```\n",
    }
    for name, mutated in mutations.items():
        assert not _accepted(mutated), f"mutation silently accepted: {name}"
