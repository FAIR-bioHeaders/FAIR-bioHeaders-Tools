# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Regenerate tests/data/jats14/NOTICE.md from the embedded template plus
live source slices, and refresh the template constant in the test when the
prose intentionally changes. See tests/jats_xsd_test.py header comment."""

import base64
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))
from jats_xsd_test import _MARKERS, DATA, build_notice  # noqa: E402


def main() -> int:
    built = build_notice()
    (DATA / "NOTICE.md").write_bytes(built)
    template = built
    for marker, *_rest in _MARKERS:
        pattern = re.compile(rb"```text\n.*?\n```\n", re.S)
        template = pattern.sub(marker, template, count=1)
    b64 = base64.b64encode(template).decode()
    wrapped = "\n    ".join(b64[i : i + 96] for i in range(0, len(b64), 96))
    test = (ROOT / "tests" / "jats_xsd_test.py").read_text()
    test = re.sub(
        r'_TEMPLATE = _b64\.b64decode\(\n    """.*?"""\n\)',
        '_TEMPLATE = _b64.b64decode(\n    """%s"""\n)' % wrapped,
        test,
        flags=re.S,
    )
    (ROOT / "tests" / "jats_xsd_test.py").write_text(test)
    print("NOTICE.md + template regenerated")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
