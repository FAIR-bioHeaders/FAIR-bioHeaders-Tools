# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Migrate through the installed binding (specs/020 P11, T061;
contracts/migrate.md M13.2): ``Engine.migrate``, ``Engine.migrate_path``
with ``commit``, ``Engine.ledger_merge``, ``migrate_check_paths`` and
``AtomicOutput``, and the error mapping (M6.5, M9.2, T054a item 29)."""

import gzip
import json
import os
import subprocess
import sys
import threading
from decimal import Decimal

import fair_bioheaders_tools as fht
import pytest

RAW_MAIN = (
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json"
)
TARGET = "https://w3id.org/fair-bioheaders/fhr/v1.0.0"
URI = "https://identifiers.org/taxonomy:9606"
OTHER = "A" * 43 + "="
PLACEHOLDER = "caPY59m/5GoHrL9jOutg0Il2fM0uDvhKgWBB6iWE6aE="

#: Every top-level key of the M9 document (M9: always present).
DOCUMENT_KEYS = {
    "report_version",
    "operation",
    "status",
    "container",
    "compression",
    "source",
    "target",
    "checksum",
    "changes",
    "operations_applied",
    "needs",
    "source_warnings",
    "warnings",
    "diagnostics",
    "ledger_entry",
    "output_bytes",
    "error",
    "provenance",
}


@pytest.fixture(scope="module")
def engine():
    """Migrating needs the v1.0.0 targets: the ``family-1`` profile, the
    default (T022b)."""
    engine = fht.Engine()
    assert engine.provenance["profile_id"] == "family-1"
    return engine


def fhr21(uri=True):
    taxon = {"name": "Homo sapiens"}
    if uri:
        taxon["uri"] = URI
    return {
        "schema": RAW_MAIN,
        "schemaVersion": "2.1",
        "genome": "Synthetic genome",
        "taxon": taxon,
        "version": "1.0.0",
        "metadataAuthor": [{"name": "A. Person"}],
        "assemblyAuthor": [{"name": "A. Person"}],
        "dateCreated": "2026-12-20",
        "masking": "not-masked",
        "checksum": PLACEHOLDER,
    }


def fhp12(parent):
    return {
        "schema": "https://w3id.org/fair-bioheaders/fhp/v0.8.0",
        "schemaVersion": "1.2",
        "proteome": "Synthetic proteins",
        "sourceType": "predicted",
        "taxon": {"name": "Homo sapiens", "uri": URI},
        "version": "1.0.0",
        "metadataAuthor": [{"name": "A. Person"}],
        "dateCreated": "2026-12-20",
        "derivedFrom": [
            {"headerType": "FHR", "checksum": parent, "relationship": "translatedFrom"}
        ],
        "checksum": PLACEHOLDER,
    }


def stamped(engine, record, body=b">c1\nACGT\n", container="fasta"):
    """A stamped file of ``record`` (combine, as the C ABI's tests do)."""
    result = engine.combine(
        json.dumps(record).encode(),
        body,
        metadata_container="metadata-json",
        container=container,
    )
    assert result.output is not None, result.diagnostics
    return result.output


@pytest.fixture(scope="module")
def parent(engine):
    return stamped(engine, fhr21())


def codes(items):
    return [item["code"] for item in items]


# ---------------------------------------------------------------- results


def test_migrated_in_memory(engine, parent):
    report = engine.migrate(parent, "auto", label="genome.fa")
    assert set(report) == DOCUMENT_KEYS | {"output"}
    assert report["report_version"] == "1.0"
    assert report["operation"] == "migrate"
    assert report["status"] == "migrated"
    assert report["container"] == "fasta"
    assert report["compression"] == "plain"
    assert report["source"]["header_type"] == "FHR"
    assert report["source"]["rule"] == "V8"
    assert report["source"]["schema"] == RAW_MAIN
    assert report["target"] == {
        "header_type": "FHR",
        "release": "v1.0.0",
        "schema": TARGET,
        "schema_version": "3.0",
    }
    assert report["checksum"]["verified"] is True
    output = report["output"]
    assert isinstance(output, bytes) and output.startswith(b";~")
    assert report["output_bytes"] == len(output)
    assert report["error"] is None
    assert report["needs"] == [] and report["diagnostics"] == []
    kinds = [change["kind"] for change in report["changes"]]
    assert kinds[:2] == ["schema", "schemaVersion"] and kinds[-1] == "checksum"
    entry = report["ledger_entry"]
    assert entry["file"] == "genome.fa" and entry["header_type"] == "FHR"
    assert entry["old"] == report["checksum"]["before"]
    assert entry["new"] == report["checksum"]["after"]
    assert report["provenance"]["profile_id"] == "family-1"
    # snake_case on this surface (M9): no camelCase document keys.
    assert "reportVersion" not in report and "ledgerEntry" not in report
    assert "header_line" in report["source_warnings"][0]
    # The output verifies under v1.0.0 (M10.1).
    verified = engine.verify(output)
    assert verified.valid, verified.diagnostics
    assert verified.selection.release == "v1.0.0"
    # Idempotence (M10.3): the output is unchanged, with an identity entry.
    again = engine.migrate(output, "fasta")
    assert again["status"] == "unchanged" and again["output"] is None
    assert again["ledger_entry"]["old"] == again["ledger_entry"]["new"]
    # Any buffer is accepted.
    assert engine.migrate(bytearray(parent), "fasta")["output"] == output
    assert engine.migrate(memoryview(parent), "fasta")["output"] == output


def test_needs_input_then_operations_edits_and_json_text(engine):
    data = stamped(engine, fhr21(uri=False))
    report = engine.migrate(data, "fasta")
    assert report["status"] == "needs-input"
    assert report["output"] is None and report["output_bytes"] == 0
    assert report["ledger_entry"] is None
    assert [need["pointer"] for need in report["needs"]] == ["/taxon/uri"]
    assert codes(report["diagnostics"]) == ["MIGRATE.needs-input"]
    assert {"pointer", "reason", "message", "suggestions"} <= set(report["needs"][0])
    operations = [{"op": "add", "path": "/taxon/uri", "value": URI}]
    edits = [{"op": "set", "path": "/taxon/uri", "value": URI}]
    results = [
        engine.migrate(data, "fasta", operations),
        engine.migrate(data, "fasta", edits=edits),
        engine.migrate(data, "fasta", json.dumps(operations)),
        engine.migrate(data, "fasta", json.dumps(operations).encode()),
        engine.migrate(data, "fasta", tuple(operations)),
        engine.migrate(data, "fasta", edits=json.dumps(edits)),
    ]
    assert all(r["status"] == "migrated" for r in results)
    assert len({r["output"] for r in results}) == 1
    assert results[0]["operations_applied"] == 1
    assert results[0]["changes"][0] == {
        "kind": "operation",
        "op": "add",
        "pointer": "/taxon/uri",
        "from": None,
        "to": URI,
    }


def test_refused(engine, parent):
    tampered = parent.replace(b"ACGT", b"ACGA")
    report = engine.migrate(tampered, "fasta")
    assert report["status"] == "refused"
    assert report["output"] is None and report["ledger_entry"] is None
    assert report["checksum"]["verified"] is False
    assert codes(report["diagnostics"])[0].startswith("MIGRATE.")
    # A limit decides a refusal alone (M3: exit 4).
    small = fht.Engine("family-1", limits={"header_bytes": 64})
    limited = small.migrate(parent, "fasta")
    assert limited["status"] == "refused"
    assert codes(limited["diagnostics"]) == ["LIMIT.header-bytes"]


def test_metadata_and_exact_numbers(engine):
    text = json.dumps(fhr21()).encode()
    report = engine.migrate(text, "metadata-json")
    assert report["status"] == "migrated"
    migrated = json.loads(report["output"])
    assert migrated["schema"] == TARGET and migrated["schemaVersion"] == "3.0"
    assert report["ledger_entry"] is None
    # A Decimal operation value reaches the engine with its digits: one that
    # binary64 cannot hold is a need, never rounded (T054a); the document
    # gives decimals as float, or Decimal with exact_decimals.
    exact_value = Decimal("0.1000000000000000000001")
    operations = [{"op": "add", "path": "/x-size", "value": exact_value}]
    plain = engine.migrate(text, "metadata-json", operations)
    assert plain["status"] == "needs-input"
    assert [n["reason"] for n in plain["needs"]] == ["number-not-representable"]
    assert "0.1000000000000000000001" in plain["needs"][0]["message"]
    assert plain["changes"][0]["to"] == 0.1
    # report_json keeps the engine's text: the digits are all there.
    assert isinstance(plain, fht.MigrateResult) and isinstance(plain, dict)
    document = json.loads(plain.report_json, parse_float=Decimal)
    assert document["changes"][0]["to"] == exact_value
    assert "output" not in document
    assert {k: v for k, v in plain.items() if k != "output"} == json.loads(
        plain.report_json
    )
    exact = fht.Engine(exact_decimals=True)
    assert exact.migrate(text, "metadata-json", operations)["changes"][0]["to"] == (
        exact_value
    )
    kept = engine.migrate(
        text,
        "metadata-json",
        [{"op": "add", "path": "/x-size", "value": Decimal("2.5")}],
    )
    assert kept["status"] == "migrated" and b'"x-size": 2.5' in kept["output"]
    big = 10**40
    report = engine.migrate(
        text, "metadata-json", [{"op": "add", "path": "/x-big", "value": big}]
    )
    assert report["changes"][0]["to"] == big


def test_report_json_is_the_engine_text(engine, parent, tmp_path):
    """``report_json`` is the M9 document text, unchanged (the text for a
    report file); the dict rounds decimals to float."""
    text = json.dumps(fhr21()).encode()
    tiny = engine.migrate(
        text, "metadata-json", '[{"op": "add", "path": "/x-tiny", "value": 1e-400}]'
    )
    assert tiny["status"] == "needs-input"
    assert tiny["changes"][0]["to"] == 0.0
    exact = json.loads(tiny.report_json, parse_float=Decimal)
    assert exact["changes"][0]["to"] == Decimal("1e-400")
    # A negative zero: the output keeps it, the engine's document gives 0.0
    # (both forms), the dict too.
    zero = engine.migrate(
        text, "metadata-json", '[{"op": "add", "path": "/x-zero", "value": -0.0}]'
    )
    assert b'"x-zero": -0.0' in zero["output"]
    assert json.loads(zero.report_json)["changes"][0]["to"] == 0.0
    source = tmp_path / "genome.fa"
    source.write_bytes(parent)
    with engine.migrate_path(source, tmp_path / "out.fa") as result:
        assert json.loads(result.report_json) == result.report
        assert result.commit() is result.report


def test_gzip_input(engine, parent, tmp_path):
    plain = engine.migrate(parent, "fasta")
    report = engine.migrate(gzip.compress(parent), "auto")
    assert report["status"] == "migrated"
    assert report["compression"] == "gzip"
    # The engine always returns plain bytes (M2).
    assert report["output"] == plain["output"]
    source = tmp_path / "genome.fa.gz"
    source.write_bytes(gzip.compress(parent))
    with engine.migrate_path(source, tmp_path / "out.fa") as result:
        assert result.report["compression"] == "gzip"
        result.commit()
    assert (tmp_path / "out.fa").read_bytes() == plain["output"]


def test_check_only(engine, parent, tmp_path):
    real = engine.migrate(parent, "fasta")
    check = engine.migrate(parent, "fasta", check=True)
    assert check["status"] == "migrated" and check["output"] is None
    assert check["output_bytes"] == real["output_bytes"]
    assert check["checksum"]["after"] == real["checksum"]["after"]
    assert check["ledger_entry"] == real["ledger_entry"]
    source = tmp_path / "genome.fa"
    source.write_bytes(parent)
    before = sorted(os.listdir(tmp_path))
    with engine.migrate_path(source, check=True) as result:
        assert result.report["status"] == "migrated"
        assert result.report["output_bytes"] == real["output_bytes"]
        # A check writes no ledger (M8.3): host misuse, plain text.
        with pytest.raises(RuntimeError, match="check_only") as error:
            result.ledger_merge(None)
        assert not hasattr(error.value, "document")
        assert result.commit() == result.report
    assert sorted(os.listdir(tmp_path)) == before
    # check_only with an output, and no output without it: bad-options.
    for kwargs in ({"output": tmp_path / "x.fa", "check": True}, {}):
        with pytest.raises(fht.MigrateUsageError) as error:
            engine.migrate_path(source, **kwargs)
        assert error.value.code == "bad-options"
    assert not (tmp_path / "x.fa").exists()


# ---------------------------------------------------------------- errors


def test_usage_errors(engine, parent):
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.migrate(parent, "fasta", [{"op": "remove", "path": "/genomeSynonym/7"}])
    e = error.value
    assert isinstance(e, ValueError)
    assert e.code == "pointer-not-found" and e.pointer == "/genomeSynonym/7"
    document = e.document
    assert set(document) == DOCUMENT_KEYS
    assert document["status"] == "usage-error"
    assert document["error"] == {
        "kind": "usage",
        "code": "pointer-not-found",
        "pointer": "/genomeSynonym/7",
        "message": document["error"]["message"],
    }
    # Selection had run: the source identity is kept (M9.2).
    assert document["source"]["header_type"] == "FHR"
    assert document["container"] == "fasta"
    # An argument the engine never sees as a value: bad-options, no pointer.
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.migrate(parent, "fastq")
    assert error.value.code == "bad-options" and error.value.pointer is None
    assert error.value.document["source"] is None
    assert error.value.document["error"]["kind"] == "usage"
    for operations, code in [
        ("[", "bad-options"),
        ("", "bad-options"),
        # A part cannot set another option.
        ('[], "check_only": true', "bad-options"),
        ([{"op": "move", "path": "/a", "from": "/b"}], "unsupported-operation"),
        ([{"op": "add", "path": "", "value": {}}], "reserved-pointer"),
        ([{"op": "test", "path": "/genome", "value": "x"}], "test-failed"),
        ([{"op": "add", "path": "/checksum", "value": OTHER}], "reserved-pointer"),
    ]:
        with pytest.raises(fht.MigrateUsageError) as error:
            engine.migrate(parent, "fasta", operations)
        assert error.value.code == code, (operations, error.value)
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.migrate(parent, "fasta", ledger=[{"source": "x"}])
    assert error.value.code == "bad-options"
    # The python profile has no v1.0.0 target.
    with pytest.raises(fht.MigrateUsageError) as error:
        fht.Engine("python").migrate(parent, "fasta")
    assert error.value.code == "no-target"
    assert error.value.document["provenance"]["profile_id"] == "python"
    # Python types that are not data are TypeError, before the engine runs.
    with pytest.raises(TypeError):
        engine.migrate(parent, "fasta", 42)
    with pytest.raises(TypeError):
        engine.migrate(
            parent, "fasta", [{"op": "add", "path": "/x", "value": object()}]
        )
    with pytest.raises(TypeError):
        engine.migrate(parent, "fasta", check=1)
    with pytest.raises(TypeError):
        engine.migrate(parent, "fasta", label=1)
    with pytest.raises(ValueError):
        engine.migrate(
            parent, "fasta", [{"op": "add", "path": "/x", "value": float("nan")}]
        )


def test_option_parts_are_read_on_their_own(engine, parent):
    """Each JSON-text part is read alone: messages name the part and count
    positions from its start, and each part has the metadata_bytes cap."""
    for key in ("operations", "edits", "ledger"):
        with pytest.raises(fht.MigrateUsageError) as error:
            engine.migrate(parent, "fasta", **{key: "[,]"})
        message = str(error.value)
        assert error.value.code == "bad-options"
        assert f"{key}: " in message and "line 1 column 2" in message, message
        assert "options document" not in message
    tight = fht.Engine(limits={"metadata_bytes": 4096})
    text = json.dumps(fhr21()).encode()
    long = '[{"op": "add", "path": "/x-a", "value": "' + "y" * 5000 + '"}]'
    with pytest.raises(fht.MigrateUsageError) as error:
        tight.migrate(text, "metadata-json", long)
    assert "operations is over the metadata_bytes limit" in str(error.value)


def test_unencodable_arguments_are_bad_options(engine, parent):
    """A lone surrogate or a non-finite number cannot reach the engine as a
    value: bad-options, a ValueError with the document."""
    cases = [
        {"operations": [{"op": "add", "path": "/x-a", "value": "\ud800"}]},
        {"operations": '[{"op": "add", "path": "/x-a", "value": "\ud800"}]'},
        {"edits": [{"op": "set", "path": "/x-a", "value": float("nan")}]},
        {"operations": [{"op": "add", "path": "/x-a", "value": Decimal("NaN")}]},
        {"label": "genome\udcff.fa"},
    ]
    for kwargs in cases:
        with pytest.raises(ValueError) as error:
            engine.migrate(parent, "fasta", **kwargs)
        assert isinstance(error.value, fht.MigrateUsageError), kwargs
        assert error.value.code == "bad-options"
        assert error.value.document["error"]["code"] == "bad-options"
    with pytest.raises(fht.MigrateUsageError):
        engine.ledger_merge("\ud800", None)
    # A wrong type stays TypeError.
    with pytest.raises(TypeError):
        engine.migrate(parent, "fasta", operations=42)


def test_unencodable_paths_are_bad_options(engine, parent, tmp_path):
    """A ``str`` path the file system encoding cannot represent (a lone
    surrogate that is not a surrogate escape) is bad-options with the
    document, for every named path; surrogate escapes stay valid. On
    Windows a lone surrogate is representable (WTF-16): a valid name."""
    source = tmp_path / "genome.fa"
    source.write_bytes(parent)
    bad = str(tmp_path / "x\ud800.fa")
    output = tmp_path / "out.fa"
    if sys.platform == "win32":
        fht.migrate_check_paths(source, bad)
        with fht.AtomicOutput(bad) as out:
            out.write(b"x")
            out.commit()
        assert sorted(os.listdir(tmp_path)) == ["genome.fa", "x\ud800.fa"]
        with open(bad, "rb") as written:
            assert written.read() == b"x"
        return
    calls = [
        lambda: engine.migrate_path(bad, output),
        lambda: engine.migrate_path(source, bad),
        lambda: engine.migrate_path(source, output, report=bad),
        lambda: engine.migrate_path(source, output, ledgers=[bad]),
        lambda: engine.migrate_path(source, output, patch=bad),
        lambda: fht.migrate_check_paths(bad),
        lambda: fht.migrate_check_paths(source, output, ledgers=[bad]),
        lambda: fht.AtomicOutput(bad),
        lambda: fht.AtomicOutput(bad, engine=fht.Engine("python")),
    ]
    for call in calls:
        with pytest.raises(ValueError) as error:
            call()
        assert isinstance(error.value, fht.MigrateUsageError)
        assert error.value.code == "bad-options" and error.value.pointer is None
        assert "U+D800" in str(error.value)
        assert error.value.document["error"]["code"] == "bad-options"
    assert os.listdir(tmp_path) == ["genome.fa"]
    # A surrogate escape (undecodable bytes) is a valid name: never
    # bad-options. A file system may still refuse to create it (APFS takes
    # only UTF-8 names: EILSEQ on macOS); that is the I/O error the file
    # system gives (M13.1: a temporary file that cannot be created is an
    # I/O error), with its document, and nothing is created.
    escaped = tmp_path / os.fsdecode(b"out\xff.fa")
    probe = tmp_path / os.fsdecode(b"probe\xff.fa")
    try:
        probe.write_bytes(b"")
    except OSError as error:
        refused = error.errno
    else:
        refused = None
        probe.unlink()
    fht.migrate_check_paths(source, escaped)
    if refused is None:
        with fht.AtomicOutput(escaped) as out:
            out.write(b"x")
            out.commit()
        assert escaped.read_bytes() == b"x"
    else:
        with pytest.raises(OSError) as error:
            fht.AtomicOutput(escaped)
        assert not isinstance(error.value, ValueError)
        assert error.value.errno == refused
        assert error.value.document["error"]["kind"] == "io"
        assert os.listdir(tmp_path) == ["genome.fa"]


@pytest.fixture(params=["default", "640 digits, _pydecimal"])
def int_limits(request, monkeypatch):
    """The interpreter as it is, and with the least integer string-conversion
    limit ``sys.set_int_max_str_digits`` accepts (where it exists, 3.11 and
    later) and the pure-Python ``_pydecimal`` as ``decimal`` (as where
    ``_decimal`` is not built, CPython 3.15 test runners): neither may bound
    an exact integer either way."""
    if request.param == "default":
        yield
        return
    import _pydecimal

    monkeypatch.setitem(sys.modules, "decimal", _pydecimal)
    # The package's own reference too, so no path can reach the C module.
    monkeypatch.setattr(fht, "decimal", _pydecimal)
    if not hasattr(sys, "set_int_max_str_digits"):
        yield
        return
    old = sys.get_int_max_str_digits()
    sys.set_int_max_str_digits(640)
    try:
        yield
    finally:
        sys.set_int_max_str_digits(old)


def _digits_unbounded(value):
    """``str(value)`` with no digit limit, as a reference."""
    if not hasattr(sys, "set_int_max_str_digits"):
        return str(value)
    old = sys.get_int_max_str_digits()
    sys.set_int_max_str_digits(0)
    try:
        return str(value)
    finally:
        sys.set_int_max_str_digits(old)


def test_exact_json_integers_at_any_size(int_limits):
    """Integers become their exact digits, whatever the digit limit: chunk
    boundaries, zero runs that need padding, both signs."""
    values = [0, 1, -1, 2**63, -(2**63) - 1, 7 * 10**3000 + 5, -(10**5000 + 7)]
    for bits in (1999, 2000, 2001, 4000, 4001, 14300, 50000):
        values += [2**bits - 1, 2**bits, 2**bits + 1, -(2**bits)]
    for digits in (603, 604, 1206, 4300, 4301, 20000):
        values += [10**digits - 1, 10**digits, 10**digits + 1]
    values.append(int("9" * 640) ** 9 + 12345)
    references = [_digits_unbounded(v) for v in values]
    for value, reference in zip(values, references):
        assert fht._exact_json([value]) == f"[{reference}]", len(reference)

    class Count(int):
        def __repr__(self):
            return "Count"

    # An int subclass converts by its value, not its repr.
    assert fht._exact_json(Count(10**5000)) == "1" + "0" * 5000


def test_integers_past_the_string_limit_are_exact(engine, int_limits):
    """An ``int`` over CPython's 4300-digit string-conversion limit reaches
    the engine exactly and comes back exactly, also with the least limit and
    the pure-Python ``decimal``, and with ``exact_decimals``."""
    text = json.dumps(fhr21()).encode()
    big = -(10**5000 + 7)
    for each in (engine, fht.Engine(exact_decimals=True)):
        report = each.migrate(
            text, "metadata-json", [{"op": "add", "path": "/x-big", "value": big}]
        )
        assert report["status"] == "migrated"
        assert report["changes"][0]["to"] == big
        assert b'"x-big": -1' + b"0" * 4999 + b"7" in report["output"]


def test_io_errors_carry_the_document(engine, tmp_path):
    with pytest.raises(FileNotFoundError) as error:
        engine.migrate_path(tmp_path / "missing.fa", tmp_path / "out.fa")
    assert error.value.document["status"] == "error"
    assert error.value.document["error"]["kind"] == "io"
    assert error.value.document["error"]["code"] is None
    # An input that is a directory is the caller's argument: bad-options.
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.migrate_path(tmp_path, tmp_path / "out.fa")
    assert error.value.code == "bad-options"
    for bad in ("", "a\0b"):
        with pytest.raises(fht.MigrateUsageError) as error:
            engine.migrate_path(bad, tmp_path / "out.fa")
        assert error.value.code == "bad-options"


# ---------------------------------------------------------------- files


def test_path_commit_order_and_ledger(engine, parent, tmp_path):
    source = tmp_path / "genome.fa"
    source.write_bytes(parent)
    target = tmp_path / "genome.v1.fa"
    expected = engine.migrate(parent, "fasta", label="genome.v1.fa")
    with engine.migrate_path(source, target, label="genome.v1.fa") as result:
        assert result.report["status"] == "migrated"
        assert result.report == {k: v for k, v in expected.items() if k != "output"}
        # Written to a temporary file beside the target, not yet in place.
        assert not target.exists()
        pending = [
            n for n in os.listdir(tmp_path) if n.startswith(".genome.v1.fa.fhmigrate-")
        ]
        assert len(pending) == 1
        # The ledger names the output only after a successful commit (M8.3).
        with pytest.raises(RuntimeError, match="commit"):
            result.ledger_merge(None)
        assert result.commit() == result.report
        assert target.read_bytes() == expected["output"]
        assert not (tmp_path / pending[0]).exists()
        ledger = result.ledger_merge(None, source="ledger.json")
        with pytest.raises(RuntimeError, match="already committed"):
            result.commit()
    document = json.loads(ledger)
    assert document == {"ledger_version": "1.0", "entries": [expected["ledger_entry"]]}
    assert ledger.endswith("\n")
    # The same through Engine.ledger_merge, and merging is idempotent.
    assert engine.ledger_merge(None, expected["ledger_entry"]) == ledger
    assert engine.ledger_merge(ledger, expected["ledger_entry"]) == ledger
    empty = json.dumps({"ledger_version": "1.0", "entries": []}, indent=2) + "\n"
    assert engine.ledger_merge(" \n", None) == empty
    assert source.read_bytes() == parent  # the input is never written

    # The child names the parent's old checksum; the ledger maps it (M8.2).
    old, new = expected["ledger_entry"]["old"], expected["ledger_entry"]["new"]
    child = stamped(engine, fhp12(old), body=b">p1\nMKV\n", container="fhp-fasta")
    without = engine.migrate(child, "fhp-fasta")
    assert without["status"] == "migrated"
    assert "MIGRATE.parent-unmapped" in codes(without["warnings"])
    items = [{"source": "ledger.json", "document": ledger}]
    with_ledger = engine.migrate(child, "fhp-fasta", ledger=items)
    assert with_ledger["status"] == "migrated"
    change = {
        "kind": "parent-checksum",
        "pointer": "/derivedFrom/0/checksum",
        "from": old,
        "to": new,
    }
    assert change in with_ledger["changes"]
    assert engine.verify(with_ledger["output"]).valid
    assert f"checksum: {new}".encode() in with_ledger["output"]
    # The ledger option may also be JSON text.
    as_text = engine.migrate(child, "fhp-fasta", ledger=json.dumps(items))
    assert as_text["output"] == with_ledger["output"]
    # The child's own entry joins the ledger (the chain, M8.4).
    chained = json.loads(engine.ledger_merge(ledger, with_ledger["ledger_entry"]))
    assert [e["header_type"] for e in chained["entries"]] == ["FHR", "FHP"]


def test_ledger_errors(engine, parent):
    entry = engine.migrate(parent, "fasta")["ledger_entry"]
    conflicting = dict(entry, new=OTHER)
    ledger = engine.ledger_merge(None, entry)
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.ledger_merge(ledger, conflicting, source="genome.ledger")
    assert error.value.code == "ledger-conflict"
    assert "genome.ledger line" in str(error.value)
    # The same conflict between ledgers given to migrate (M8.1).
    second = engine.ledger_merge(None, conflicting)
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.migrate(
            parent,
            "fasta",
            ledger=[
                {"source": "a", "document": ledger},
                {"source": "b", "document": second},
            ],
        )
    assert error.value.code == "ledger-conflict"
    # A later minor reads but is never rewritten (M8, T054a item 7).
    later = json.dumps({"ledger_version": "1.7", "entries": []})
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.ledger_merge(later, entry)
    assert error.value.code == "bad-ledger"
    for bad in ("{", json.dumps({"ledger_version": "2.0", "entries": []})):
        with pytest.raises(fht.MigrateUsageError) as error:
            engine.ledger_merge(bad, None)
        assert error.value.code == "bad-ledger"
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.ledger_merge(None, dict(entry, old="not canonical"))
    assert error.value.code == "bad-ledger"
    for shape in (
        {"old": entry["old"]},
        dict(entry, extra=1),
        "x",
        dict(entry, file=1),
    ):
        with pytest.raises(TypeError):
            engine.ledger_merge(None, shape)


def test_unchanged_writes_nothing_and_close_deletes(engine, parent, tmp_path):
    current = engine.migrate(parent, "fasta")["output"]
    source = tmp_path / "current.fa"
    source.write_bytes(current)
    target = tmp_path / "copy.fa"
    with engine.migrate_path(source, target) as result:
        assert result.report["status"] == "unchanged"
        result.commit()
        # A file result with no output: its identity entry may be written.
        entries = json.loads(result.ledger_merge(None))["entries"]
        assert entries == [result.report["ledger_entry"]]
    assert not target.exists()
    # Leaving the block without a commit deletes the temporary output.
    source.write_bytes(parent)
    with engine.migrate_path(source, target) as result:
        assert result.report["status"] == "migrated"
    assert sorted(os.listdir(tmp_path)) == ["current.fa"]
    with pytest.raises(RuntimeError, match="closed"):
        result.commit()
    # A commit that fails (the target became a directory) deletes the
    # temporary file; the result cannot be committed again.
    result = engine.migrate_path(source, target)
    target.mkdir()
    with pytest.raises(OSError) as error:
        result.commit()
    assert error.value.document["error"]["kind"] == "io"
    assert error.value.document["source"]["header_type"] == "FHR"
    with pytest.raises(RuntimeError, match="already committed, or its commit failed"):
        result.commit()
    with pytest.raises(RuntimeError, match="commit"):
        result.ledger_merge(None)
    result.close()
    assert sorted(os.listdir(tmp_path)) == ["copy.fa", "current.fa"]


def test_check_paths_collisions(engine, parent, tmp_path):
    source = tmp_path / "genome.fa"
    source.write_bytes(parent)
    fht.migrate_check_paths(
        source, tmp_path / "out.fa", tmp_path / "r.json", [tmp_path / "l.json"]
    )
    cases = [
        ((source, source), {}),
        ((source, tmp_path / "out.fa"), {"report": tmp_path / "out.fa"}),
        # New names that differ in case or by full case mapping (M13.1).
        ((source, tmp_path / "out.fa"), {"ledgers": [tmp_path / "OUT.FA"]}),
        ((source, tmp_path / "Stra\u00dfe.fa"), {"report": tmp_path / "STRASSE.fa"}),
        ((source, None), {"patch": source}),
        (
            (source, tmp_path / "a.fa"),
            {"ledgers": [tmp_path / "l.json", tmp_path / "l.json"]},
        ),
    ]
    for args, kwargs in cases:
        with pytest.raises(fht.MigrateUsageError) as error:
            fht.migrate_check_paths(*args, **kwargs)
        assert error.value.code == "same-file", (args, kwargs)
        assert error.value.document["status"] == "usage-error"
    os.link(source, tmp_path / "hard.fa")
    if sys.platform == "win32":
        # The Windows identity is the canonical path (M13.1's open gap: the
        # volume serial number and file index are not in stable std), so a
        # hard link is another file there.
        fht.migrate_check_paths(source, tmp_path / "hard.fa")
    else:
        with pytest.raises(fht.MigrateUsageError) as error:
            fht.migrate_check_paths(source, tmp_path / "hard.fa")
        assert error.value.code == "same-file"
    # A report or ledger target that is not a regular file: bad-options.
    (tmp_path / "dir").mkdir()
    with pytest.raises(fht.MigrateUsageError) as error:
        fht.migrate_check_paths(source, tmp_path / "o.fa", report=tmp_path / "dir")
    assert error.value.code == "bad-options"
    # The engine argument gives the document its provenance.
    with pytest.raises(fht.MigrateUsageError) as error:
        fht.migrate_check_paths(source, source)
    assert error.value.document["provenance"]["profile_id"] == "family-1"
    with pytest.raises(fht.MigrateUsageError) as error:
        fht.migrate_check_paths(source, source, engine=fht.Engine("python"))
    assert error.value.document["provenance"]["profile_id"] == "python"
    # migrate_path checks too, before the input is read.
    with pytest.raises(fht.MigrateUsageError) as error:
        engine.migrate_path(source, source)
    assert error.value.code == "same-file"
    assert source.read_bytes() == parent
    with pytest.raises(TypeError):
        fht.migrate_check_paths(source, ledgers=str(source))
    if sys.platform != "win32":
        # Undecodable names are kept exactly, and fold around their bytes.
        base = os.fsencode(tmp_path)
        undecodable = base + b"/out\xff.fa"
        fht.migrate_check_paths(os.fsencode(source), undecodable)
        fht.migrate_check_paths(source, undecodable, report=base + b"/out\xfe.fa")
        with pytest.raises(fht.MigrateUsageError):
            fht.migrate_check_paths(source, undecodable, report=base + b"/OUT\xff.fa")


def test_atomic_output(tmp_path):
    target = tmp_path / "report.json"
    with fht.AtomicOutput(target) as out:
        assert out.write(b"{") == 1
        out.write(bytearray(b"}"))
        assert not target.exists()
        out.commit()
        with pytest.raises(RuntimeError, match="already committed"):
            out.write(b"x")
        with pytest.raises(RuntimeError, match="already committed"):
            out.commit()
    assert target.read_bytes() == b"{}"
    # Without a commit the temporary file is deleted; the target is kept.
    with fht.AtomicOutput(target) as out:
        out.write(b"partial")
        assert any(
            n.startswith(".report.json.fhmigrate-") for n in os.listdir(tmp_path)
        )
    assert os.listdir(tmp_path) == ["report.json"]
    assert target.read_bytes() == b"{}"
    with pytest.raises(RuntimeError, match="closed"):
        out.write(b"x")
    with pytest.raises(RuntimeError, match="closed"):
        out.commit()
    with pytest.raises(ValueError, match="leave"):
        with fht.AtomicOutput(tmp_path / "x") as out:
            out.write(b"x")
            raise ValueError("leave")
    assert os.listdir(tmp_path) == ["report.json"]
    # A target that is not a regular file: bad-options; no directory: OSError.
    (tmp_path / "dir").mkdir()
    with pytest.raises(fht.MigrateUsageError) as error:
        fht.AtomicOutput(tmp_path / "dir")
    assert error.value.code == "bad-options"
    with pytest.raises(OSError) as error:
        fht.AtomicOutput(tmp_path / "missing" / "x")
    assert error.value.document["error"]["kind"] == "io"
    if hasattr(os, "symlink") and sys.platform != "win32":
        # Symbolic links in the target are resolved.
        os.symlink(target, tmp_path / "link.json")
        with fht.AtomicOutput(tmp_path / "link.json") as out:
            out.write(b"[]")
            out.commit()
        assert os.path.islink(tmp_path / "link.json")
        assert target.read_bytes() == b"[]"


def test_atomic_output_write_types(tmp_path):
    target = tmp_path / "out.bin"
    native = fht._default_engine()._native.atomic_output(str(target))
    # A wrong type is TypeError and costs nothing: the file is kept.
    for bad in ("text", [1, 2], 3, None):
        with pytest.raises(TypeError):
            native.write(bad)
    assert native.write(b"a") == 1
    assert native.write(bytearray(b"b")) == 1
    assert native.write(memoryview(b"cd")) == 2
    native.commit()
    assert target.read_bytes() == b"abcd"
    with fht.AtomicOutput(tmp_path / "x") as out:
        with pytest.raises(TypeError):
            out.write("text")
        out.write(b"kept")
        out.commit()
    assert (tmp_path / "x").read_bytes() == b"kept"


def test_atomic_output_close_during_a_write(tmp_path):
    """A close from another thread wins over a write in flight, whatever the
    interleaving: the write either ran first (then close deletes the file)
    or raises RuntimeError; a later commit always raises and nothing
    reaches the target."""
    data = b"x" * (64 << 20)
    for _ in range(3):
        target = tmp_path / "big.bin"
        out = fht.AtomicOutput(target)
        errors = []

        def write():
            try:
                out.write(data)
            except RuntimeError as error:
                errors.append(error)

        thread = threading.Thread(target=write)
        thread.start()
        out.close()
        thread.join()
        for error in errors:
            assert "closed" in str(error) or "in use" in str(error)
        with pytest.raises(RuntimeError, match="closed"):
            out.commit()
        with pytest.raises(RuntimeError, match="closed"):
            out.write(b"y")
        assert os.listdir(tmp_path) == []


def test_engine_work_runs_detached(engine, parent):
    """Calls from several threads give one result (engine work releases the
    GIL, and the engine is shared)."""
    expected = engine.migrate(parent, "fasta")["output"]
    results = []

    def run():
        results.append(engine.migrate(parent, "fasta")["output"])

    threads = [threading.Thread(target=run) for _ in range(4)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert results == [expected] * 4


def test_an_incomplete_atomic_output_replaces_nothing(tmp_path):
    """A write that fails part-way (as on a full disk) cannot be committed."""
    if sys.platform == "win32":
        return  # No file size limit there to make a write fail.
    target = tmp_path / "out.txt"
    target.write_text("old")
    child = """
import resource, sys
import fair_bioheaders_tools as fht

output = fht.AtomicOutput(sys.argv[1])
resource.setrlimit(resource.RLIMIT_FSIZE, (1000, 1000))
output.write(b"a" * 900)
try:
    output.write(b"b" * 900)
except OSError as e:
    print(type(e).__name__, e.document["error"]["kind"])
for call in (lambda: output.write(b"c"), output.commit):
    try:
        call()
    except fht.StateError as e:
        print("StateError", e.document["error"]["kind"], str(e).split(":")[0])
    except RuntimeError as e:
        print("RuntimeError")
"""
    ran = subprocess.run(
        [sys.executable, "-c", child, str(target)], capture_output=True, text=True
    )
    assert ran.stdout.splitlines() == [
        "OSError io",
        "StateError internal invalid state",
        "StateError internal invalid state",
    ], ran.stderr
    assert target.read_text() == "old"
    assert os.listdir(tmp_path) == ["out.txt"]
