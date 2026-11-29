# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Regenerate tests/data/jats14/NOTICE.md from the committed template.

Maintenance workflow (v8): NOTICE.md is a PURE DERIVED artifact.

    1. edit prose in tests/data/jats14/NOTICE.template.md - the three
       {{MARKER}} slots are fixed; the template may not contain any
       quotation fences (a test enforces that);
    2. run: python3 scripts/gen_notice.py
    3. commit template and notice together; the fidelity test recomputes
       the notice from template + live source bytes, so quotes can only
       change when the vendored sources change (spec-lane events).

No extraction from the generated artifact exists anymore - the v7 helper
surface (swap/hide/retag quotations then re-baseline) is structurally
gone. Writes are single-file (NOTICE.md) and skipped when unchanged, so
there is no partial-write state: the template is the only editable source
of prose, and tests/jats_xsd_test.py never needs editing for notice work.
"""

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tests"))

from jats_xsd_test import build_notice  # noqa: E402

DATA = ROOT / "tests" / "data" / "jats14"


def main() -> int:
    built = build_notice()
    target = DATA / "NOTICE.md"
    if target.read_bytes() == built:
        print("NOTICE.md already current; nothing written")
        return 0
    target.write_bytes(built)
    print("NOTICE.md regenerated from template + live source bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
