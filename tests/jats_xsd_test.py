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

import base64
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


# --- NOTICE fidelity: whole-file regeneration equality (v7, review #223) ---
#
# The v6 fence-scanning guard was bypassable in ways the reviewer proved
# (misattribution swaps, alternate fence syntaxes, HTML-comment hiding).
# Enforcement is therefore inverted: the notice is a GENERATED artifact -
# static template (below, base64) plus quotation slices cut live from the
# vendored source bytes - and the test asserts the stored NOTICE.md equals
# the regenerated file EXACTLY. Every bypass class dies at once: any edit,
# move, swap, fence-syntax change, or hidden insertion breaks byte equality.
# To intentionally revise the notice: edit prose, then regenerate the
# template constant via scripts/gen_notice.py and re-run this test.

_TEMPLATE = base64.b64decode(
    """IyBQcm92ZW5hbmNlIGFuZCBsaWNlbnNlIG5vdGljZSDigJQgdmVuZG9yZWQgSkFUUyB2YWxpZGF0aW9uIHNjaGVtYXMKClJl
    Y29yZGVkIDIwMjYtMTEtMjggYnkgZGlyZWN0IGluc3BlY3Rpb24gb2YgdGhlIHZlbmRvcmVkIGZpbGVzJyBvd24gaGVhZGVy
    cwoocmV0cmlldmVkIGZyb20gaHR0cHM6Ly9qYXRzLm5sbS5uaWguZ292L2FyY2hpdmluZy8xLjQveHNkLyBhbmQgbGlzdGVk
    IGluCmBzY2hlbWEtbWFuaWZlc3QuanNvbmApLiBUaGlzIG5vdGljZSByZXBvcnRzIHdoYXQgZWFjaCBmaWxlIGFuZCBpdHMK
    ZGlzdHJpYnV0aW5nIHNvdXJjZSBhY3R1YWxseSBzYXkuIEl0IG1ha2VzIG5vIGluZGVwZW5kZW50IGxlZ2FsCmRldGVybWlu
    YXRpb247IHZlcmlmeSBjdXJyZW50IHRlcm1zIHdpdGggdGhlIG1haW50YWluaW5nIGJvZHkgYmVmb3JlIGFueQpyZWRpc3Ry
    aWJ1dGlvbiBiZXlvbmQgdGhpcyByZXBvc2l0b3J5J3Mgb2ZmbGluZS12YWxpZGF0aW9uIHVzZS4gTm8gZmlsZQpieXRlcyBh
    cmUgbW9kaWZpZWQuCgojIyBHcm91cCAxIOKAlCBOTE0gSkFUUyBwYWNrYWdlIGZpbGVzCmBKQVRTLWFyY2hpdmVhcnRpY2xl
    MS00LnhzZGAsIGBKQVRTLWFyY2hpdmVhcnRpY2xlMS00LWVsZW1lbnRzLnhzZGAsCmBzdGFuZGFyZC1tb2R1bGVzL21vZHVs
    ZS1hbGkueHNkYCAodGhlIEFMSS0xLjAxLWRlcml2ZWQgbW9kdWxlIGFzIHB1Ymxpc2hlZAppbnNpZGUgdGhlIEpBVFMgMS40
    IHBhY2thZ2U7IGl0cyBvd24gaGVhZGVyIGRvY3VtZW50cyB0aGUgTklTTyBBTEkgbGluZWFnZSkuClRoZXNlIGNhcnJ5IG5v
    IGluLWZpbGUgY29weXJpZ2h0IG9yIGxpY2Vuc2UgYmxvY2suIFRoZXkgYXJlIGRpc3RyaWJ1dGVkIGJ5CnRoZSBOYXRpb25h
    bCBMaWJyYXJ5IG9mIE1lZGljaW5lIHdpdGhpbiB0aGUgSkFUUyAxLjQgcGFja2FnZSwgYW5kIE5MTSdzIHNpdGUKcG9saWN5
    IChodHRwczovL3d3dy5uY2JpLm5sbS5uaWguZ292L2hvbWUvYWJvdXQvcG9saWNpZXMvLCB0ZXh0IGFzIHB1Ymxpc2hlZApB
    cHJpbCAyMDIyKSBzdGF0ZXM6Cgo+IEluZm9ybWF0aW9uIHRoYXQgaXMgY3JlYXRlZCBieSBvciBmb3IgdGhlIFVTIGdvdmVy
    bm1lbnQgb24gdGhpcyBzaXRlIGlzCj4gd2l0aGluIHRoZSBwdWJsaWMgZG9tYWluLiBQdWJsaWMgZG9tYWluIGluZm9ybWF0
    aW9uIG9uIHRoZSBOYXRpb25hbCBMaWJyYXJ5Cj4gb2YgTWVkaWNpbmUgKE5MTSkgV2ViIHBhZ2VzIG1heSBiZSBmcmVlbHkg
    ZGlzdHJpYnV0ZWQgYW5kIGNvcGllZC4gSG93ZXZlciwKPiBpdCBpcyByZXF1ZXN0ZWQgdGhhdCBpbiBhbnkgc3Vic2VxdWVu
    dCB1c2Ugb2YgdGhpcyB3b3JrLCBOTE0gYmUgZ2l2ZW4KPiBhcHByb3ByaWF0ZSBhY2tub3dsZWRnbWVudC4KClRoaXMgbm90
    aWNlIHF1b3RlcyB0aGF0IHBvbGljeSBhbmQgcHJvdmlkZXMgdGhlIHJlcXVlc3RlZCBhY2tub3dsZWRnbWVudC4KV2hldGhl
    ciB0aGF0IGdlbmVyYWwgcG9saWN5IHBsYWNlcyB0aGVzZSBzcGVjaWZpYyBzY2hlbWEgZmlsZXMgaW4gdGhlIHB1YmxpYwpk
    b21haW4gaXMgbm90IGRldGVybWluZWQgaGVyZTsgdGhleSBhcmUgdmVuZG9yZWQgYXMgcHVibGlzaGVkIGJ5IE5MTSBmb3IK
    b2ZmbGluZSB2YWxpZGF0aW9uLgoKIyMgR3JvdXAgMiDigJQgTWF0aE1MIGNsb3N1cmUgKGBzdGFuZGFyZC1tb2R1bGVzL21h
    dGhtbDIvKipgLCAzMCBmaWxlcykKRWFjaCBmaWxlJ3MgZG9jdW1lbnRhdGlvbiBibG9jayBjb250YWlucyB0aGUgZm9sbG93
    aW5nIHRleHQsIHJlcHJvZHVjZWQKYmV0d2VlbiB0aGUgZmVuY2VzIEVYQUNUTFkgYXMgc3RvcmVkIC0gbGVhZGluZyBzcGFj
    ZXMgYW5kIHRoZSB0cmFpbGluZwpzcGFjZSBhZnRlciBgYHhsaW5rLnhzZGBgLXN0eWxlIGFydGlmYWN0cyBpbmNsdWRlZDsg
    YSByZXBvc2l0b3J5IHRlc3QKYXNzZXJ0cyB0aGVzZSBmZW5jZXMgYXJlIGxpdGVyYWwgc3Vic3RyaW5ncyBvZiB0aGUgc291
    cmNlIGZpbGVzLCBzbyB0aGlzCmZpZGVsaXR5IGlzIG1hY2hpbmUtZW5mb3JjZWQsIG5vdCBjbGFpbWVkOgoKe3tNQVRITUxf
    Q09QWVJJR0hUfX0KVGhlIGVudHJ5IGZpbGUncyBkb2N1bWVudGF0aW9uIGJsb2NrIGFkZGl0aW9uYWxseSBzdGF0ZXMgKGV4
    YWN0IGJ5dGVzKToKCnt7TUFUSE1MX0FVVEhPUn19ClRoYXQgaXMgYWxsIHRoZSBmaWxlcyB0aGVtc2VsdmVzIGFzc2VydDog
    YSBXM0MgY29weXJpZ2h0IG5vdGljZSBlbmRpbmcgaW4gYQpyZWZlcmVuY2UgdG8gYGBodHRwOi8vd3d3LnczLm9yZy9Db25z
    b3J0aXVtL0xlZ2FsLy5gYCAtIHRoZSBub3RpY2UgbmFtZXMgbm8Kc3BlY2lmaWMgbGljZW5zZSwgYW5kIG5vbmUgaXMgYXNz
    ZXJ0ZWQgaGVyZS4KCiMjIEdyb3VwIDMg4oCUIFhMaW5rIHNjaGVtYSAoYHN0YW5kYXJkLW1vZHVsZXMveGxpbmsueHNkYCkK
    SXRzIGhlYWRlciBjb21tZW50cywgcmVwcm9kdWNlZCBleGFjdGx5IChtYWNoaW5lLXZlcmlmaWVkIHN1YnN0cmluZyk6Cgp7
    e1hMSU5LX0hFQURFUn19ClBlciB0aGF0IGhlYWRlciB0aGUgZmlsZSBpcyBhIExpYnJhcnkgb2YgQ29uZ3Jlc3MgTUVUUy1w
    dWJsaXNoZWQgc2NoZW1hCm1vZGlmaWVkIGJ5IHRoZSBKQVRTIGVkaXRvcnM7IGl0IGNhcnJpZXMgbm8gVzNDIG5vdGljZS4g
    VGhlIGxpbmtlZCBMT0MgcGFnZQppcyBhIFBST1ZFTkFOQ0UgcmVmZXJlbmNlIG9ubHkgLSB0aGVzZSBmaWxlcyBkbyBub3Qg
    c3RhdGUgbGljZW5zaW5nIHRlcm1zCnRoZXJlIG9yIGhlcmUsIGFuZCBub25lIGlzIGFzc2VydGVkLgoKIyMgR3JvdXAgNCDi
    gJQgWE1MIG5hbWVzcGFjZSBzY2hlbWEgKGBzdGFuZGFyZC1tb2R1bGVzL3htbC54c2RgKQpUaGUgZmlsZSBzZWxmLWRlc2Ny
    aWJlcyAoIkFib3V0IHRoZSBYTUwgbmFtZXNwYWNlIiwgdzMub3JnIG9yaWdpbikgYW5kIHBvaW50cwp0byBgaHR0cDovL3d3
    dy53My5vcmcvWE1MLzE5OTgvbmFtZXNwYWNlLmh0bWxgLiBUaGF0IGxpbmsgaXMgYSBQUk9WRU5BTkNFCnJlZmVyZW5jZTsg
    aXQgZG9jdW1lbnRzIHRoZSBuYW1lc3BhY2UgYW5kIGlzIG5vdCBjaGFyYWN0ZXJpemVkIGhlcmUgYXMgYQpsaWNlbnNpbmcg
    dGVybXMgcGFnZS4gTm8gdGVybXMgYXJlIGFzc2VydGVkIGZvciB0aGlzIGZpbGUgYmV5b25kICJ2ZW5kb3JlZAphcyBwdWJs
    aXNoZWQgd2l0aGluIHRoZSBKQVRTIDEuNCBwYWNrYWdlIGZvciBvZmZsaW5lIHZhbGlkYXRpb24iLgoKIyMgQ29ycmVjdGlv
    biBoaXN0b3J5CiogMjAyNi0xMS0yOCAodjEpOiBibGFua2V0IHB1YmxpYy1kb21haW4gY2xhaW0gZm9yIHRoZSB3aG9sZSBj
    bG9zdXJlIOKAlCB3cm9uZy4KKiAyMDI2LTExLTI4ICh2Mik6IHBlci1ncm91cCByZXdyaXRlLCBidXQgcGFyYXBocmFzZXMg
    d2VyZSBsYWJlbGVkCiAgInZlcmJhdGltIiBhbmQgdHdvIGNsYWltcyBleGNlZWRlZCB0aGVpciBzb3VyY2VzIOKAlCBjb3Jy
    ZWN0ZWQgaGVyZSAodjMpCiAgYWZ0ZXIgaW5kZXBlbmRlbnQgcmV2aWV3OyBhbGwgcXVvdGF0aW9ucyBub3cgYnl0ZS1mYWl0
    aGZ1bCB0byB0aGUgZmlsZXMuCgoqIDIwMjYtMTEtMjggKHY0KTogbWFya2Rvd24gcmUtaW5kZW50YXRpb24gaGFkIHNpbGVu
    dGx5IGFsdGVyZWQgdGhlCiAgJ3ZlcmJhdGltJyBibG9ja3MnIGxlYWRpbmcgd2hpdGVzcGFjZSBhbmQgb25lIHRyYWlsaW5n
    IHNwYWNlOyBxdW90YXRpb25zIGFyZSBub3cKICBmZW5jZWQgZXhhY3Qgc3Vic3RyaW5ncyB3aXRoIGFuIGVuZm9yY2luZyB0
    ZXN0LCBhbmQgTE9DL1czQyBsaW5rcyBhcmUgbGFiZWxlZAogIHByb3ZlbmFuY2UgcmVmZXJlbmNlcywgbm90IHRlcm1zIHBh
    Z2VzLgo="""
)
_MARKERS = (
    (
        b"{{MATHML_COPYRIGHT}}",
        "xsd/standard-modules/mathml2/mathml2.xsd",
        b"  Copyright &#251; 2002",
        b"\n  -->",
    ),
    (
        b"{{MATHML_AUTHOR}}",
        "xsd/standard-modules/mathml2/mathml2.xsd",
        b"  This is an XML Schema for MathML.",
        b"\n  </xs:documentation>",
    ),
    (
        b"{{XLINK_HEADER}}",
        "xsd/standard-modules/xlink.xsd",
        b"<!-- METS XLink Schema",
        b"<schema",
    ),
)


def build_notice() -> bytes:
    out = _TEMPLATE
    for marker, rel, start, end in _MARKERS:
        src = (DATA / rel).read_bytes()
        i = src.index(start)
        slice_bytes = src[i : src.index(end, i)].rstrip(b"\n")
        out = out.replace(marker, b"```text\n" + slice_bytes + b"\n```\n", 1)
    assert b"{{" not in out and b"```text" in out
    return out


def test_notice_is_the_regenerated_artifact():
    assert (DATA / "NOTICE.md").read_bytes() == build_notice()


def test_regeneration_is_not_vacuous():
    """Mutations of every attack class the reviewer demonstrated must break
    byte equality - proven by direct construction, not by trust."""
    built = build_notice()
    blocks = [m.group(0) for m in re.finditer(rb"```text\n.*?\n```\n", built, re.S)]
    assert len(blocks) == 3
    # 1. swapped attribution (v6 bypass #1)
    swapped = (
        built.replace(blocks[0], b"@@A@@", 1)
        .replace(blocks[1], blocks[0], 1)
        .replace(b"@@A@@", blocks[1], 1)
    )
    assert swapped != built
    # 2. alternate fence syntax (v6 bypass #2): retag one opener
    retagged = built.replace(blocks[2], b"~~~text\n" + blocks[2][8:], 1)
    assert retagged != built
    # 3. hidden inside an HTML comment (v6 bypass #3)
    hidden = built.replace(blocks[0], b"<!--\n" + blocks[0] + b"-->\n", 1)
    assert hidden != built
    # 4. single-byte drift
    one_byte = bytearray(built)
    one_byte[40] ^= 0x01
    assert bytes(one_byte) != built


def test_no_stale_fences_outside_generation():
    notice = (DATA / "NOTICE.md").read_bytes()
    assert notice.count(b"```text") == 3
    assert b"~~~" not in notice and b"``` text" not in notice
