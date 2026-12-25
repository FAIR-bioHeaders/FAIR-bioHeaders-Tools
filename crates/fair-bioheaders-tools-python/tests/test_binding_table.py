# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The cross-binding table (specs/021 PR-07, FR-003, FR-006) through the
installed binding: each options document of
``crates/fair-bioheaders-tools/tests/data/binding/cases.json`` raises the
exception with the code, pointer and message written there.

Python gives ``operations``, ``edits`` and ``ledger`` each as its own JSON
text, so a case of a whole options document (``options``) has no form here,
and where a message counts from the start of its text or names it, the case
has a ``part_message``. Engine options are typed arguments: an engine case
with a ``text`` has no form here either. ``known-differences.json`` must
match what differs today exactly, and may only shrink."""

import json
from pathlib import Path

import fair_bioheaders_tools as fht

DATA = (
    Path(__file__).resolve().parents[2] / "fair-bioheaders-tools/tests/data/binding"
)
#: The exception of each return code.
EXCEPTIONS = {3: ValueError, 8: fht.ProfileError}


def load(name):
    return json.loads((DATA / name).read_text(encoding="utf-8"))


def return_code(error):
    codes = [rc for rc, kind in EXCEPTIONS.items() if isinstance(error, kind)]
    return codes[0] if len(codes) == 1 else type(error).__name__


def migrate(table, case):
    engine = fht.Engine(**case.get("engine", {}))
    source = table["inputs"][case["input"]]
    parts = dict(case["parts"])
    if "check_only" in parts:
        parts["check"] = parts.pop("check_only")
    try:
        result = engine.migrate(
            source["text"].encode("utf-8"), source["container"], **parts
        )
    except Exception as error:  # noqa: BLE001 - any exception is compared
        document = error.document["error"]
        assert document["code"] == error.code
        assert document["pointer"] == error.pointer
        assert str(error) == f"{error.code}: {document['message']}"
        return {
            "rc": return_code(error),
            "code": error.code,
            "pointer": error.pointer,
            "message": document["message"],
        }
    return {"rc": 0, "status": result["status"]}


def engine_of(case):
    try:
        fht.Engine(**case["options"])
    except Exception as error:  # noqa: BLE001 - any exception is compared
        return {"rc": return_code(error), "message": str(error)}
    return {"rc": 0}


def test_the_table_through_python():
    table = load("cases.json")
    found = {}
    ran = 0
    for case in table["migrate"]:
        if "parts" not in case:
            continue
        expect = dict(case["expect"])
        if "part_message" in case:
            expect["message"] = case["part_message"]
        got = migrate(table, case)
        ran += 1
        if got != expect:
            found[f"migrate/{case['name']}"] = got
    for case in table["engine"]:
        if "text" in case:
            continue
        got = engine_of(case)
        ran += 1
        if got != case["expect"]:
            found[f"engine/{case['name']}"] = got
    print(f"{ran} cases")
    assert found == load("known-differences.json")["python"], json.dumps(
        found, indent=1
    )
