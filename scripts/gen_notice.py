# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Maintenance helper for tests/data/jats14/NOTICE.md (fidelity guard v7).

NOTICE.md is a GENERATED artifact: an immutable prose template with three
marker slots, plus quotation slices cut live from the vendored source files.
This script is the ONLY supported way to change the notice's PROSE:

    1. edit tests/data/jats14/NOTICE.md prose freely;
    2. DO NOT hand-edit the three ```text quotation fences;
    3. run:  python3 scripts/gen_notice.py

Behaviour: it extracts the template FROM the edited file by replacing each
expected fenced quotation block with its marker - each block must still be
byte-identical to the live source slice, or the script ABORTS without
writing anything (quote changes come from the sources, never from prose
edits). It then rewrites the template constant in tests/jats_xsd_test.py
and regenerates NOTICE.md from template+sources, so the file on disk always
equals build_notice() afterwards. Prose OUTSIDE the fences is preserved
exactly; anything inside them is normalized to the sources.

Threat-model note (review #223): this guard protects fidelity against
accidents and silent drift, not against coordinated edits of template,
notice, sources AND manifest together; template changes must be reviewed
as source changes.
"""

import base64
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))

from jats_xsd_test import DATA, _MARKERS  # noqa: E402

_TEST_PATH = ROOT / "tests" / "jats_xsd_test.py"


def extract_template(notice: bytes) -> bytes:
    template = notice
    for marker, rel, start, end in _MARKERS:
        src = (DATA / rel).read_bytes()
        i = src.index(start)
        slice_bytes = src[i : src.index(end, i)].rstrip(b"\n")
        block = b"```text\n" + slice_bytes + b"\n```\n"
        if template.count(block) != 1:
            raise SystemExit(
                f"ABORT: quotation for {marker.decode()} is missing, duplicated, "
                "or edited in NOTICE.md - quotations may only change by the "
                "sources changing; nothing was written"
            )
        template = template.replace(block, marker, 1)
    if template.count(b"```text") != 0:
        raise SystemExit(
            "ABORT: unaccounted ```text fence in NOTICE.md (fourth quotation "
            "or altered opener); nothing was written"
        )
    return template


def main() -> int:
    notice_path = DATA / "NOTICE.md"
    notice = notice_path.read_bytes()
    template = extract_template(notice)  # validates BEFORE any write
    rebuilt = build_notice_with(template)
    if rebuilt != notice:
        print(
            "note: quotation whitespace inside the fences was normalized to the "
            "source bytes; prose is preserved"
        )
    test = _TEST_PATH.read_text(encoding="utf-8")
    b64 = base64.b64encode(template).decode()
    wrapped = "\n    ".join(b64[i : i + 96] for i in range(0, len(b64), 96))
    new_test, n = re.subn(
        r'_TEMPLATE = base64\.b64decode\(\n    """.*?"""\n\)',
        '_TEMPLATE = base64.b64decode(\n    """%s"""\n)' % wrapped,
        test,
        flags=re.S,
    )
    if n != 1:
        raise SystemExit(
            "ABORT: template constant not found in tests/jats_xsd_test.py "
            "(did its call style change?); nothing was written"
        )
    _TEST_PATH.write_text(new_test, encoding="utf-8")
    notice_path.write_bytes(rebuilt)
    print("NOTICE.md and the embedded template regenerated and validated")
    return 0


def build_notice_with(template: bytes) -> bytes:
    out = template
    for marker, rel, start, end in _MARKERS:
        src = (DATA / rel).read_bytes()
        i = src.index(start)
        slice_bytes = src[i : src.index(end, i)].rstrip(b"\n")
        out = out.replace(marker, b"```text\n" + slice_bytes + b"\n```\n", 1)
    if b"{{" in out:
        raise SystemExit("ABORT: unresolved marker; nothing was written")
    return out


if __name__ == "__main__":
    raise SystemExit(main())
