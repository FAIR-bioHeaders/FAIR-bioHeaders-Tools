# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Installed-wheel regressions for the PR #276 sequence-buffer fixes."""

import array
import hashlib

import pytest
from conftest import REPO

SEQ = b">s\nACGT\n"
TABLE = (REPO / "examples/example.microdata.fhr.html").read_text(encoding="utf-8")


def typed_array():
    values = array.array("I")
    values.frombytes(SEQ)
    return values


@pytest.mark.parametrize(
    "sequence",
    [
        SEQ,
        bytearray(SEQ),
        memoryview(SEQ).cast("I"),
        memoryview(SEQ).cast("B", shape=(2, 4)),
        typed_array(),
    ],
    ids=["bytes", "bytearray", "typed-view", "two-dimensional-view", "array"],
)
def test_microdata_embed_preserves_contiguous_buffer_bytes(engine, sequence):
    expected = engine.microdata_embed(TABLE, SEQ)
    actual = engine.microdata_embed(TABLE, sequence)
    assert actual == expected
    assert actual["status"] == "embedded"
    assert actual["combined"]["output"].endswith(SEQ)
    assert actual["sequence_sha256"] == hashlib.sha256(SEQ).hexdigest()


def test_microdata_embed_refuses_strided_buffer(engine):
    with pytest.raises(ValueError, match="C-contiguous"):
        engine.microdata_embed(TABLE, memoryview(SEQ)[::2])
