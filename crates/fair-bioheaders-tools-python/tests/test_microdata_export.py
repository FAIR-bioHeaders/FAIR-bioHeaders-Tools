# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Installed-wheel semantic and buffer regressions for the microdata bindings."""

import array
import hashlib
import json
import re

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


CASES = [
    (
        "FHR",
        "examples/example.microdata.fhr.html",
        "v0.6.0",
        "2.1",
        "genome",
        "fasta",
        SEQ,
    ),
    (
        "FHP",
        "examples/r4-current/fhp/minimal-predicted.microdata.fhp.html",
        "v0.6.0",
        "1.2",
        "proteome",
        "fhp-fasta",
        b">s\nMPEPTIDE\n",
    ),
    (
        "FHGFF3",
        "examples/r4-current/fhgff3/minimal-reference.microdata.fhgff3.html",
        "v0.4.0",
        "1.0",
        "annotation",
        "gff3",
        b"##gff-version 3\nchr1\t.\tgene\t1\t4\t.\t+\t.\tID=g\n",
    ),
]


def metadata_only_table(relative_path):
    table = (REPO / relative_path).read_text(encoding="utf-8")
    # Remove the actual placeholder field, so a missing prerequisite cannot
    # masquerade as proof that metadata-only export avoids invented checksums.
    table, count = re.subn(
        r'<span itemprop="checksum" data-fhr-type="string">[^<]*</span>',
        "",
        table,
    )
    assert count == 1
    return table


@pytest.mark.parametrize("format", ["yaml", "json"])
@pytest.mark.parametrize("family,fixture,contract,version,key,container,payload", CASES)
def test_microdata_export_document_and_provenance(
    engine, format, family, fixture, contract, version, key, container, payload
):
    table = metadata_only_table(fixture)
    result = engine.microdata_export(table, family=family, format=format)
    assert result["status"] == "exported"
    document = result["document"]
    assert result["document_text"].encode("utf-8") == document
    report = engine.validate(document, container=f"metadata-{format}")
    # This is metadata-only, deliberately not a complete file-bound record.
    assert not report.valid
    assert report.layers["yaml"].status == "pass"
    assert report.layers["selection"].status == "pass"
    assert report.first_error().message == "'checksum' is a required property"
    assert [d.message for d in report.diagnostics if d.severity == "error"] == [
        "'checksum' is a required property"
    ]
    assert (
        report.metadata["schema"]
        == f"https://w3id.org/fair-bioheaders/{family.lower()}/{contract}"
    )
    assert report.metadata["schemaVersion"] == version
    assert report.metadata[key]
    assert result["record"]["family"] == family
    assert result["record"]["contract"] == contract
    assert key in result["record"]["value_keys"]
    assert "checksum" not in result["record"]["value_keys"]
    assert b"checksum" not in document
    if format == "json":
        metadata = json.loads(document)
        assert metadata == report.metadata
    provenance = result["provenance"]
    assert provenance["source_sha256"] == hashlib.sha256(table.encode()).hexdigest()
    assert provenance["family"] == family
    assert provenance["contract"] == contract
    assert provenance["contract_id"] == result["record"]["contract_id"]
    assert provenance["format"] == f"metadata-{format}"
    assert re.fullmatch("[0-9a-f]{64}", provenance["contract_sha256"])
    assert provenance["engine"]["profile_id"] == "python"


@pytest.mark.parametrize("family,fixture,contract,version,key,container,payload", CASES)
def test_microdata_embed_independent_verify_and_tamper(
    engine, family, fixture, contract, version, key, container, payload
):
    table = metadata_only_table(fixture)
    result = engine.microdata_embed(table, payload, family=family, container=container)
    assert result["status"] == "embedded"
    combined = result["combined"]
    assert combined["header_type"] == family
    # GFF3 keeps its version directive before the embedded header.
    body = payload.removeprefix(b"##gff-version 3\n")
    assert combined["output"].endswith(body)
    if container == "gff3":
        assert combined["output"].startswith(b"##gff-version 3\n#~schema:")
    assert result["sequence_sha256"] == hashlib.sha256(payload).hexdigest()
    report = engine.verify(combined["output"], container=container)
    assert report.valid, report.first_error()
    assert report.checksum.matches is True
    assert combined["checksum"] == report.checksum.stated == report.checksum.computed
    # Change only payload bytes, retaining a syntactically valid file/header.
    changed = bytearray(body)
    changed[-2] ^= 1
    tampered = combined["output"][: -len(body)] + changed
    assert tampered != combined["output"]
    bad = engine.verify(tampered, container=container)
    assert not bad.valid
    assert bad.checksum.matches is False


@pytest.mark.parametrize("operation", ["export", "embed"])
def test_microdata_refuses_fht(engine, operation):
    with pytest.raises(ValueError, match="FHT.*follow-up"):
        if operation == "export":
            engine.microdata_export(TABLE, family="FHT")
        else:
            engine.microdata_embed(TABLE, SEQ, family="FHT")


@pytest.mark.parametrize(
    "table,match",
    [
        ("<div>no record</div>", "expected exactly one FHR item scope"),
        (TABLE.replace("v0.6.0", "v999.0.0"), "unsupported schema version"),
        (TABLE.replace(">2.1<", ">999<"), "metadata contract: SCHEMA.fhr"),
    ],
)
def test_microdata_export_propagates_table_and_contract_errors(engine, table, match):
    assert table != TABLE
    with pytest.raises(ValueError, match=match):
        engine.microdata_export(table)


def test_microdata_refuses_unknown_format_and_container(engine):
    with pytest.raises(ValueError, match="unknown export format"):
        engine.microdata_export(TABLE, format="xml")
    with pytest.raises(ValueError, match="sequence container"):
        engine.microdata_embed(TABLE, SEQ, container="metadata-json")
