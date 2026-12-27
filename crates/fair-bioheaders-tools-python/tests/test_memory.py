# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Python allocations that fail while a result or an exception is built.

Each is made to fail in turn (CPython's own ``_testcapi.set_nomemory``). The
call then raises ``MemoryError``, or succeeds or fails as it does with
memory: never a ``PanicException``, never an exception without its
attributes, and never an abort, which is why the calls run in a child
process.
"""

import subprocess
import sys

import pytest

pytest.importorskip("_testcapi")

CHILD = r"""
import re, sys, _testcapi
import fair_bioheaders_tools as f

native = f.Engine(exact_decimals=True)._native
FASTA = (b';~schema: https://w3id.org/fair-bioheaders/fhr/v0.4.0\n;~x-a: [1.5, 7]\n>s\nACGT\n')
GFF = b"##gff-version 3\n#~a: b\nchr1\ts\tgene\t1\t9\t.\t+\t.\tID=g\n"
VALUE = b'[{"op":"add","path":"/x-a","value":[1.5,1e300,123456789012345678901234567890,true,null,"t",{"k":[]}]}]'


def finished():
    stream = native.stream("verify", "fasta")
    stream.finish()
    return stream


def fed():
    stream = native.stream("verify", "fasta")
    stream.feed(FASTA)
    return stream


NONE = lambda: None
# name: (what a call needs, the call, whether every later allocation may fail
# too: not where PyO3 itself reads a text argument, which then aborts)
CALLS = {
    "report": (fed, lambda s: s.finish(), True),
    "state": (finished, lambda s: s.finish(), True),
    "provenance": (NONE, lambda _: native.provenance, True),
    "stats": (NONE, lambda _: native.vital_stats_bytes(FASTA), True),
    "seqcol": (NONE, lambda _: native.seqcol_bytes(FASTA), True),
    "ledger-error": (NONE, lambda _: native.ledger_merge(b"[1", None, "s"), True),
    "header-report": (NONE, lambda _: native.gff3_header_report("x.gff3", GFF, None), False),
    "fhgm": (NONE, lambda _: native.fhgm_check_models(GFF, [], True, "native"), False),
    "migrate": (NONE, lambda _: native.migrate_bytes("fasta", FASTA, VALUE, None, None, False, None), False),
    "usage-error": (NONE, lambda _: native.migrate_bytes("fasta", FASTA, b'[{"op":"no"}]', None, None, False, None), False),
    "io-error": (NONE, lambda _: native.atomic_output(sys.argv[2]), False),
    "argument": (NONE, lambda _: native.verify_bytes("verify", "zz", b""), False),
}


def outcome(call, given, n=None, stop=None):
    if n is not None:
        _testcapi.set_nomemory(n, stop)
    try:
        result = call(given)
        _testcapi.remove_mem_hooks()
        return "result", result
    # Never kept: Python has only a few spare MemoryErrors.
    except BaseException as e:
        _testcapi.remove_mem_hooks()
        if type(e) is MemoryError:
            return "memory", None
        names = ("code", "pointer", "document", "errno", "filename")
        return type(e).__name__, str(e), [getattr(e, n, None) for n in names]


def shown(outcome):  # a temporary file has a random name
    return re.sub("fhmigrate-[A-Za-z0-9]{6}", "fhmigrate-X", repr(outcome))


prepare, call, lasting = CALLS[sys.argv[1]]
expected = outcome(call, prepare())
assert expected[0] != "memory"
failed = 0
for once in (True, False) if lasting else (True,):
    same = n = 0
    while same < 40:
        given = prepare()
        got = outcome(call, given, n, n + 1 if once else 0)
        n += 1
        assert n < 5000
        # CPython 3.11 to 3.13 lose any exception, its own too (int("x")),
        # when the traceback entry for it cannot be allocated.
        lost = got[0] == "SystemError" and (3, 11) <= sys.version_info < (3, 14)
        if lost and got[1] == "error return without exception set":
            continue
        if got[0] == "memory":
            same = 0
            failed += 1
        else:
            assert shown(got) == shown(expected), (n, once, got)
            same += 1
print("failed", failed)
"""


@pytest.mark.parametrize(
    "name",
    [
        "report",
        "state",
        "provenance",
        "stats",
        "seqcol",
        "ledger-error",
        "header-report",
        "fhgm",
        "migrate",
        "usage-error",
        "io-error",
        "argument",
    ],
)
def test_each_failed_allocation_is_a_memory_error(name, tmp_path):
    child = subprocess.run(
        [sys.executable, "-c", CHILD, name, str(tmp_path / "gone" / "out.fasta")],
        capture_output=True,
        text=True,
        timeout=300,
    )
    assert child.returncode == 0, child.stderr[-3000:]
    word, failed = child.stdout.split()
    assert word == "failed" and int(failed) > 0
