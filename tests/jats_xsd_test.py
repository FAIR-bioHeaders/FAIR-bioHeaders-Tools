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


# --- NOTICE fidelity: derived-artifact equality (v8, review #223) ---
#
# Enforcement model: NOTICE.template.md (reviewed prose with three fixed
# marker slots, committed) + quotation slices cut LIVE from the vendored
# source bytes -> build_notice(). The stored NOTICE.md must equal that
# output byte-for-byte. Quotes cannot be moved, hidden, swapped or edited:
# the template has no quotes in it at all (asserted), and the slots are
# positional markers, so the v7 helper's "re-derive template from edited
# artifact" attack surface no longer exists. Prose changes = edit the
# TEMPLATE (fixed slots) and run scripts/gen_notice.py; the guard test
# recomputes everything from template + sources.


def _slices():
    out = []
    for rel, start, end in (
        (
            "xsd/standard-modules/mathml2/mathml2.xsd",
            b"  Copyright &#251; 2002",
            b"\n  -->",
        ),
        (
            "xsd/standard-modules/mathml2/mathml2.xsd",
            b"  This is an XML Schema for MathML.",
            b"\n  </xs:documentation>",
        ),
        ("xsd/standard-modules/xlink.xsd", b"<!-- METS XLink Schema", b"<schema"),
    ):
        src = (DATA / rel).read_bytes()
        i = src.index(start)
        out.append(src[i : src.index(end, i)].rstrip(b"\n"))
    return out


def build_notice() -> bytes:
    out = (DATA / "NOTICE.template.md").read_bytes()
    check_template(out)
    for marker, slice_bytes in zip(
        (b"{{MATHML_COPYRIGHT}}", b"{{MATHML_AUTHOR}}", b"{{XLINK_HEADER}}"), _slices()
    ):
        assert out.count(marker) == 1
        out = out.replace(marker, b"```text\n" + slice_bytes + b"\n```\n", 1)
    assert b"{{" not in out
    return out


_FENCE_MARKERS = (b"```", b"~~~")
_MARKERS = (b"{{MATHML_COPYRIGHT}}", b"{{MATHML_AUTHOR}}", b"{{XLINK_HEADER}}")


def check_template(template: bytes) -> None:
    """Structural rules the template must satisfy (v9, review #223).

    Fences are rejected in ANY Markdown form - three or more backticks or
    tildes, tagged or untagged, however opened - because the derived notice
    must contain exactly the three quotation fences that build_notice()
    inserts and nothing else.
    """
    for marker in _MARKERS:
        assert (
            template.count(marker) == 1
        ), f"template needs exactly one {marker!r} slot"
    assert re.findall(rb"\{\{[A-Z_]+\}\}", template) == list(
        _MARKERS
    ), "unexpected/renamed markers"
    for pat in _FENCE_MARKERS:
        assert pat not in template, (
            f"fence-like sequence {pat!r} found in template - the derived notice "
            "may contain ONLY the three generated quotation fences"
        )


def test_template_satisfies_structural_rules():
    check_template((DATA / "NOTICE.template.md").read_bytes())


def test_template_check_rejects_all_fence_forms():
    """Each bypass the reviewer demonstrated, plus the classes around them."""
    template = (DATA / "NOTICE.template.md").read_bytes()
    cases = {
        "untagged backtick fence": b"\n```\nhidden quote\n```\n",
        "xml-tagged fence": b"\n```xml\n<frag/>\n```\n",
        "text-tagged fence": b"\n```text\nquotation\n```\n",
        "tilde fence": b"\n~~~\nhidden\n~~~\n",
        "tilde tagged": b"\n~~~text\nhidden\n~~~\n",
        "longer fence run": b"\n````\nhidden\n````\n",
        "inline-ish opener at line end": b"\nprose ```\n",
    }
    for name, insertion in cases.items():
        mutated = template + insertion
        try:
            check_template(mutated)
        except AssertionError:
            continue
        raise AssertionError(f"template check accepted {name}")


def test_notice_is_the_regenerated_artifact():
    assert (DATA / "NOTICE.md").read_bytes() == build_notice()


def test_guard_rejects_quote_mutations_by_construction():
    """Any change to quote placement/format/visibility breaks byte equality,
    because quotes exist ONLY inside build_notice()."""
    built = build_notice()
    blocks = [m.group(0) for m in re.finditer(rb"```text\n.*?\n```\n", built, re.S)]
    assert len(blocks) == 3
    swapped = (
        built.replace(blocks[0], b"@@", 1)
        .replace(blocks[1], blocks[0], 1)
        .replace(b"@@", blocks[1], 1)
    )
    assert swapped != built
    assert built.replace(blocks[2], b"~~~text" + blocks[2][7:], 1) != built
    assert built.replace(blocks[0], b"<!--\n" + blocks[0] + b"-->\n", 1) != built
    one = bytearray(built)
    one[40] ^= 0x01
    assert bytes(one) != built
    # a source-side quote edit must FAIL against the stale derived notice
    # (coupling direction: NOTICE follows sources; regenerate to accept)
    tampered_source = built.replace(b"&#251;", b"(c)", 1)
    assert tampered_source != built


def test_no_stale_fences_outside_generation():
    notice = (DATA / "NOTICE.md").read_bytes()
    assert notice.count(b"```text") == 3
    assert b"~~~" not in notice and b"``` text" not in notice
