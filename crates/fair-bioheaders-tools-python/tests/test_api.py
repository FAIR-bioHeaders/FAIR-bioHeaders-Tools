# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The binding's native values, errors and ownership (Tools#208 sections 4-5)."""

import base64
import gzip
import hashlib
import io
import os
import sys
import threading
from decimal import Decimal

import fair_bioheaders_tools as fht
import pytest

FHR = """schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0
schemaVersion: '2.1'
genome: Synthetic genome
taxon:
  name: Homo sapiens
  uri: https://identifiers.org/taxonomy:9606
version: '0.0.1'
metadataAuthor:
- name: A
assemblyAuthor:
- name: B
dateCreated: '2022-03-21'
masking: soft-masked
"""

PLACEHOLDER = "checksum: '" + "A" * 43 + "='\n"


def fasta(metadata=FHR, body=b">s\nACGT\n"):
    header = "".join(f";~{line}\n" for line in metadata.splitlines()).encode()
    digest = base64.b64encode(
        hashlib.new("sha512_256", header + body).digest()
    ).decode()
    return header + f";~checksum: {digest}\n".encode() + body


def test_versions_and_provenance():
    engine = fht.Engine("python")
    assert fht.ABI_VERSION == "0.8"
    assert fht.ENGINE_VERSION
    provenance = engine.provenance
    # The binding's default is the engine default family-1 (specs/020
    # T022b); the toolkit names its python profile explicitly.
    assert provenance["profile_id"] == "python"
    assert fht.Engine().provenance["profile_id"] == "family-1"
    assert fht.Engine("family-1").provenance["profile_id"] == "family-1"
    assert provenance["limits_applied"]["in_memory_decompressed_bytes"] == (
        1 << 30,
        False,
    )
    # The SeqCol collection's own limit (ABI 0.7, specs/019), appended last.
    assert provenance["limits_applied"]["seqcol_memory_bytes"] == (1 << 31, False)
    assert list(provenance["limits_applied"])[-1] == "seqcol_memory_bytes"


@pytest.mark.parametrize(
    "lexeme,value",
    [
        ("2147483647", 2**31 - 1),
        ("2147483648", 2**31),
        ("3100000000", 3100000000),
        ("9007199254740993", 2**53 + 1),
        ("-9007199254740993", -(2**53 + 1)),
        ("9223372036854775808", 2**63),
        ("18446744073709551616", 2**64),
        ("1000000000000000000000000000000", 10**30),
        ("0x1F", 31),
    ],
)
def test_integers_are_exact_python_ints(lexeme, value):
    report = fht.Engine("python").validate(
        (FHR + PLACEHOLDER + f"x-n: {lexeme}\n").encode(), container="metadata-yaml"
    )
    assert report.valid, report.first_error()
    assert isinstance(report.metadata["x-n"], int) and not isinstance(
        report.metadata["x-n"], bool
    )
    assert report.metadata["x-n"] == value


def test_decimals_float_by_default_and_decimal_when_exact():
    data = (FHR + PLACEHOLDER + "x-a: 1.10\nx-b: 0.1\n").encode()
    default = fht.Engine("python").validate(data, container="metadata-yaml")
    assert default.metadata["x-a"] == 1.1 and isinstance(default.metadata["x-a"], float)
    assert default.metadata["x-b"] == 0.1
    exact = fht.Engine("python", exact_decimals=True).validate(
        data, container="metadata-yaml"
    )
    assert exact.metadata["x-a"] == Decimal("1.1") and isinstance(
        exact.metadata["x-a"], Decimal
    )


FHR_JSON_FIELDS = (
    '"schema": "https://w3id.org/fair-bioheaders/fhr/v0.6.0", "schemaVersion": "2.1", '
    '"genome": "Synthetic genome", "taxon": {"name": "Homo sapiens", '
    '"uri": "https://identifiers.org/taxonomy:9606"}, "version": "0.0.1", '
    '"metadataAuthor": [{"name": "A"}], "assemblyAuthor": [{"name": "B"}], '
    '"dateCreated": "2022-03-21", "masking": "soft-masked", '
    '"checksum": "' + "A" * 43 + '="'
)


def fhr_json(extra):
    return ("{" + FHR_JSON_FIELDS + ", " + extra + "}").encode()


# Review 6088963147 finding 1: before Tools#335 an integer's canonical text
# was `<digits>e0` past 1,000 digits; the binding must return the exact int,
# for both the JSON and YAML loaders and with exact_decimals on or off.
@pytest.mark.parametrize("exact_decimals", [False, True])
@pytest.mark.parametrize(
    "text,value",
    [
        ("1" + "0" * 999, 10**999),  # 1,000 digits: worked before the fix
        ("1" + "0" * 1000, 10**1000),  # 1,001 digits: ValueError before the fix
        ("-1" + "0" * 1000, -(10**1000)),
        ("1" + "0" * 999 + "7", 10**1000 + 7),
        # 5,001 digits: past Python's default int(str) digit limit as well.
        ("7" + "0" * 4999 + "1", 7 * 10**5000 + 1),
    ],
    ids=["1000-digits", "1001-digits", "negative-1001", "1001-nonround", "5001-digits"],
)
def test_integers_past_1000_digits_are_exact_ints(text, value, exact_decimals):
    engine = fht.Engine("python", exact_decimals=exact_decimals)
    for data, container in (
        (fhr_json(f'"x-value": {text}'), "metadata-json"),
        ((FHR + PLACEHOLDER + f"x-value: {text}\n").encode(), "metadata-yaml"),
    ):
        report = engine.validate(data, container=container)
        assert report.valid, report.first_error()
        got = report.metadata["x-value"]
        assert isinstance(got, int) and not isinstance(got, bool)
        assert got == value


@pytest.fixture(params=["default", "_pydecimal"])
def decimal_module(request, monkeypatch):
    """The `decimal` module the binding imports for exact decimals: the
    interpreter's own, and the pure-Python `_pydecimal` (what `decimal` is
    where `_decimal` is not built, as on CPython 3.15 test runners), whose
    `Decimal(str)` converts the digits to an int and so refuses more than
    Python's 4,300-digit limit."""
    if request.param == "_pydecimal":
        import _pydecimal

        monkeypatch.setitem(sys.modules, "decimal", _pydecimal)
        return _pydecimal
    import decimal

    return decimal


def decimal_parts(text):
    """`Decimal(text).as_tuple()`, computed without converting the digits to
    an int (so for any length, under either implementation)."""
    sign = 1 if text.startswith("-") else 0
    body = text.lstrip("+-")
    significand, _, exponent = body.lower().partition("e")
    whole, _, fraction = significand.partition(".")
    digits = tuple(int(d) for d in (whole + fraction).lstrip("0")) or (0,)
    return (sign, digits, int(exponent or 0) - len(fraction))


# Exact decimals are the canonical text's `Decimal`, under either `decimal`
# implementation (the binding builds it from its sign, digits and exponent).
@pytest.mark.parametrize(
    "text,expected",
    [
        ("1.10", "1.1"),
        ("-0.00120", "-0.0012"),
        ("1.5e+3", "1500"),
        ("1.0", "1"),
        ("-0.0", "0"),
        ("0.1e-1100", "1E-1101"),
        ("7" * 1001 + ".0", "7" * 1001),
    ],
)
def test_exact_decimals_are_the_canonical_text(text, expected, decimal_module):
    report = fht.Engine("python", exact_decimals=True).validate(
        fhr_json(f'"x-value": {text}'), container="metadata-json"
    )
    got = report.metadata["x-value"]
    assert type(got) is decimal_module.Decimal
    assert got.as_tuple() == decimal_module.Decimal(expected).as_tuple()
    assert str(got) == str(decimal_module.Decimal(expected))


# Tools#333: a finite decimal with 655,360 or more digits after its point is
# valid under R13 and reads as Python's float() of the same literal (it was
# read as infinite and refused); one past the binary64 range still is not.
# Exact, it is the same Decimal, under either `decimal` implementation.
@pytest.mark.parametrize("exact_decimals", [False, True])
@pytest.mark.parametrize(
    "text,finite",
    [
        ("1." + "0" * 655_359 + "1", True),
        ("-2.5" + "0" * 655_360 + "1e+3", True),
        (str(2**1024 - 2**970 - 1) + "." + "9" * 655_360, True),
        (str(2**1024 - 2**970) + "." + "0" * 655_360 + "1", False),
    ],
    ids=["one", "negative-exponent", "below-overflow", "overflow"],
)
def test_long_fractions_are_finite(text, finite, exact_decimals, decimal_module):
    engine = fht.Engine("python", exact_decimals=exact_decimals)
    for data, container in (
        (fhr_json(f'"x-value": {text}'), "metadata-json"),
        ((FHR + PLACEHOLDER + f"x-value: {text}\n").encode(), "metadata-yaml"),
    ):
        report = engine.validate(data, container=container)
        assert report.valid == finite, report.first_error()
        if finite:
            got = report.metadata["x-value"]
            if exact_decimals:
                assert type(got) is decimal_module.Decimal
                assert got.as_tuple() == decimal_parts(text)
            else:
                assert isinstance(got, float) and got == float(text)


# Review 6088963147 finding 2: a JSON number token obeys scalar_bytes exactly
# as the equivalent YAML scalar does.
@pytest.mark.parametrize("digits,within", [(100, True), (101, False), (200, False)])
def test_json_number_tokens_obey_scalar_bytes_like_yaml(digits, within):
    engine = fht.Engine("python", limits={"scalar_bytes": 100})
    number = "7" * digits
    for data, container in (
        (fhr_json(f'"x-value": {number}'), "metadata-json"),
        ((FHR + PLACEHOLDER + f"x-value: {number}\n").encode(), "metadata-yaml"),
    ):
        report = engine.validate(data, container=container)
        if within:
            assert report.valid, (container, report.first_error())
        else:
            assert report.outcome == "limit", container
            assert report.first_error().code == "LIMIT.scalar-bytes", container


# Review 6088963147 finding 3: in_memory_decompressed_bytes bounds the header
# lines a sequence read retains (three copies of each header byte), while the
# body streams with no total cap.
def test_memory_limit_bounds_sequence_headers():
    data = fasta()
    header = sum(len(line) for line in data.splitlines(True) if line.startswith(b";~"))
    big = fasta(body=b">s\n" + b"ACGT" * (1 << 20) + b"\n")
    for limit, outcome in (
        (100, "limit"),
        (3 * header - 1, "limit"),
        (3 * header, "valid"),
    ):
        engine = fht.Engine("python", limits={"in_memory_decompressed_bytes": limit})
        for source in (data, big):
            for op in (engine.verify, engine.validate):
                report = op(source, container="fasta")
                assert report.outcome == outcome, (limit, op)
                if outcome == "limit":
                    assert (
                        report.first_error().code
                        == "LIMIT.in-memory-decompressed-bytes"
                    )


# Tools#319 (decided 2026-12-13): a header block over both header_bytes and
# in_memory_decompressed_bytes reports the limit crossed first in byte order
# (header byte H + 1 against M // 3 + 1, header_bytes on a tie), from bytes,
# a path, a file object and a stream fed pieces of any size.
@pytest.mark.parametrize("transport", ["plain", "gzip"])
@pytest.mark.parametrize(
    "header_bytes, memory, code",
    [
        (300, 2700, "LIMIT.header-bytes"),
        (900, 900, "LIMIT.in-memory-decompressed-bytes"),
        (300, 900, "LIMIT.header-bytes"),
        (300, 899, "LIMIT.in-memory-decompressed-bytes"),
        (300, 903, "LIMIT.header-bytes"),
    ],
)
def test_the_first_limit_crossed_is_reported(
    transport, header_bytes, memory, code, tmp_path
):
    data = b";~short: x\n;~note: " + bytes(97 + (i * 7919) % 26 for i in range(1100))
    data += b"\n>s\nACGT\n"
    if transport == "gzip":
        data = gzip.compress(data)
    path = tmp_path / "x.fa"
    path.write_bytes(data)
    engine = fht.Engine(
        "python",
        limits={"header_bytes": header_bytes, "in_memory_decompressed_bytes": memory},
    )
    for op in (engine.verify, engine.validate):
        for source in (data, str(path), io.BytesIO(data)):
            assert op(source, container="fasta").first_error().code == code
    for size in (1, 2, 7, 64, 300, 301, 1000, len(data)):
        with engine.stream("verify", container="fasta") as stream:
            for i in range(0, len(data), size):
                stream.feed(data[i : i + size])
            assert stream.finish().first_error().code == code, size
    assert engine.strip(data, container="fasta").diagnostic.code == code
    out = tmp_path / "out.fa"
    assert engine.strip(path, container="fasta", output=out).diagnostic.code == code


# Tools#319 for a metadata file: metadata_bytes and in_memory_decompressed_bytes
# both count the bytes held; the first crossed is reported (metadata_bytes on
# a tie), from bytes, a path and a stream.
@pytest.mark.parametrize(
    "metadata, memory, code",
    [
        (600, 400, "LIMIT.in-memory-decompressed-bytes"),
        (400, 600, "LIMIT.metadata-bytes"),
        (400, 400, "LIMIT.metadata-bytes"),
        (401, 400, "LIMIT.in-memory-decompressed-bytes"),
    ],
)
def test_metadata_reports_the_first_limit_crossed(metadata, memory, code, tmp_path):
    data = (
        FHR.encode()
        + b"description: "
        + bytes(97 + (i * 7919) % 26 for i in range(700))
        + b"\n"
    )
    path = tmp_path / "m.yaml"
    path.write_bytes(data)
    engine = fht.Engine(
        "python",
        limits={"metadata_bytes": metadata, "in_memory_decompressed_bytes": memory},
    )
    for op in (engine.verify, engine.validate):
        for source in (data, str(path)):
            assert op(source, container="metadata-yaml").first_error().code == code
    for size in (1, 7, 399, 400, 401, len(data)):
        with engine.stream("verify", container="metadata-yaml") as stream:
            for i in range(0, len(data), size):
                stream.feed(data[i : i + size])
            assert stream.finish().first_error().code == code, size


class HeaderThenRaise(io.RawIOBase):
    """Returns ``first`` on the first read and raises on any later read."""

    def __init__(self, first):
        self._first = first
        self.reads = 0

    def readable(self):
        return True

    def read(self, size=-1):
        self.reads += 1
        if self._first is None:
            raise OSError("read after the header block")
        first, self._first = self._first, None
        return first


# Review 6088963147 finding 4: validate-only pull reads stop once the header
# block is complete (plain and gzip) and finalise from what was read; verify
# keeps reading to the end.
@pytest.mark.parametrize("transport", ["plain", "gzip"])
def test_validate_pull_read_stops_at_header(transport):
    import gzip

    data = fasta(body=b">s\n" + b"ACGT" * (1 << 20) + b"\n")
    split = data.index(b">s\n") + 3
    first = data[:split]
    if transport == "gzip":
        first = gzip.compress(first)  # one member: header block + body start
    engine = fht.Engine("python")
    reader = HeaderThenRaise(first)
    report = engine.validate(reader, container="fasta")
    assert report.valid, report.first_error()
    assert reader.reads == 1
    with pytest.raises(OSError, match="read after the header block"):
        engine.verify(HeaderThenRaise(first), container="fasta")


# Review 6091339996 finding 2: a buffered live pipe (as sys.stdin.buffer) whose
# writer stays open. read(CHUNK_SIZE) on a BufferedReader waits for 1 MiB or
# EOF; validate uses read1() and returns once the header block is complete.
@pytest.mark.skipif(not hasattr(os, "pipe"), reason="needs os.pipe")
def test_validate_does_not_wait_on_an_open_buffered_pipe():
    data = fasta(body=b">s\nACGT\n")
    read_fd, write_fd = os.pipe()
    reader = os.fdopen(read_fd, "rb")  # io.BufferedReader over the pipe
    assert isinstance(reader, io.BufferedReader)
    os.write(write_fd, data)  # the writer keeps the pipe open
    result = {}

    def run():
        try:
            result["report"] = fht.Engine("python").validate(reader, container="fasta")
        except BaseException as error:  # reported below
            result["error"] = error

    worker = threading.Thread(target=run, daemon=True)
    worker.start()
    worker.join(timeout=10)
    waited = worker.is_alive()
    os.close(write_fd)  # releases a blocked read either way
    worker.join(timeout=10)
    reader.close()
    assert not waited, "validate waited on the open pipe"
    assert "error" not in result, result.get("error")
    assert result["report"].valid, result["report"].first_error()


@pytest.mark.parametrize("bad", ["1.8e+308", ".inf", ".nan"])
def test_r13_float_path(bad):
    report = fht.Engine("python").validate(
        (FHR + PLACEHOLDER + f"x-a: {bad}\n").encode(), container="metadata-yaml"
    )
    assert report.outcome == "invalid"
    assert report.first_error().rule == "R13"


def test_verify_paths_streams_and_file_objects(tmp_path):
    data = fasta()
    path = tmp_path / "x.fhr.fasta"
    path.write_bytes(data)
    engine = fht.Engine("python")
    for source in (
        data,
        bytearray(data),
        memoryview(data),
        str(path),
        path,
        io.BytesIO(data),
    ):
        report = engine.verify(source, container="fasta")
        assert report.valid, report.first_error()
        assert report.checksum.matches is True
    with engine.stream("verify", container="fasta") as stream:
        for i in range(0, len(data), 5):
            stream.feed(data[i : i + 5])
        assert stream.finish().valid


def test_validate_skips_checksum_layer():
    report = fht.Engine("python").validate(fasta(), container="fasta")
    assert report.valid
    assert report.layers["checksum"].status == "not-run"
    assert report.layers["checksum"].not_run_reason == "not-requested"


def test_diagnostics_carry_codes_rules_and_locations():
    data = fasta(FHR.replace("soft-masked", "maybe"))
    report = fht.Engine("python").verify(data, container="fasta")
    first = report.first_error()
    assert report.outcome == "invalid"
    assert first.code == "SCHEMA.fhr" and first.layer == "schema"
    assert first.json_pointer == "/masking"
    late = fasta() + b";~late: 1\n"
    report = fht.Engine("python").verify(late, container="fasta")
    assert report.first_error().rule == "R10"
    assert report.first_error().header_line == 17


def test_unsupported_and_limit_are_distinct_outcomes():
    unsupported = fht.Engine("python").validate(
        (FHR.replace("v0.6.0", "v9.9.9") + PLACEHOLDER).encode(),
        container="metadata-yaml",
    )
    assert unsupported.outcome == "unsupported"
    assert unsupported.layers["schema"].not_run_reason == "blocked-by:selection"
    limited = fht.Engine("python", limits={"yaml_nodes": 5}).validate(
        (FHR + PLACEHOLDER).encode(), container="metadata-yaml"
    )
    assert limited.outcome == "limit"
    assert limited.first_error().code == "LIMIT.yaml-nodes"


def test_limits_cannot_be_raised_implicitly():
    with pytest.raises(ValueError):
        fht.Engine("python", limits={"header_bytes": 2 << 20})
    raised = fht.Engine("python", raise_limits={"header_bytes": 2 << 20})
    assert raised.provenance["limits_applied"]["header_bytes"] == (2 << 20, True)


def test_profile_errors():
    with pytest.raises(fht.ProfileError):
        fht.Engine("no-such-profile")
    with pytest.raises(fht.ProfileError):
        fht.Engine("test-narrow", draft_lanes=("fht",))


def test_bytes_nul_and_empty_inputs():
    body = b">s\nAC\x00\xffGT\n"
    assert fht.Engine("python").verify(fasta(body=body), container="fasta").valid
    assert fht.Engine("python").verify(b"", container="fasta").outcome == "invalid"
    report = fht.Engine("python").validate(b";~genome: \xff\n>s\n", container="fasta")
    assert report.first_error().rule == "R6"
    nul = fht.Engine("python").validate(
        (FHR + PLACEHOLDER + 'x-s: "a\\0b"\n').encode(), container="metadata-yaml"
    )
    assert nul.metadata["x-s"] == "a\x00b"


def test_threads_share_one_engine():
    engine = fht.Engine("python")
    data = fasta()
    results = []

    def work():
        for _ in range(50):
            results.append(engine.verify(data, container="fasta").valid)

    threads = [threading.Thread(target=work) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert results == [True] * 200


def test_cancel_from_another_thread():
    engine = fht.Engine("python")
    stream = engine.stream("verify", container="fasta")
    stream.feed(b";~a: 1\n")
    threading.Thread(target=stream.cancel).start()
    import time

    time.sleep(0.05)
    with pytest.raises(fht.CancelledError):
        stream.feed(b">s\n")
    stream.close()


def test_finished_stream_refuses_use():
    stream = fht.Engine("python").stream("validate", container="metadata-yaml")
    stream.feed((FHR + PLACEHOLDER).encode())
    stream.finish()
    with pytest.raises(fht.StateError):
        stream.finish()


def test_a_failure_names_its_kind():
    """Every binding words a failure as the engine does (specs/021 BL-4)."""
    engine = fht.Engine("python")._native
    stream = engine.stream("validate", "metadata-yaml")
    stream.close()
    for call in (stream.finish, lambda: stream.feed(b"")):
        with pytest.raises(fht.StateError) as state:
            call()
        assert str(state.value) == "invalid state: the stream is finished"
    with pytest.raises(OSError) as io_error:  # no errno: no strerror
        engine.verify_path("verify", "fasta", "a\0b")
    assert io_error.value.errno is None
    assert str(io_error.value).startswith("I/O error: ")
    if hasattr(engine, "_test_panic"):
        with pytest.raises(fht.InternalError, match="^internal error: "):
            engine._test_panic()


def test_internal_failures_are_contained():
    from fair_bioheaders_tools import _native

    engine = fht.Engine("python")
    if _native.FAULT_INJECTION:
        with pytest.raises(fht.InternalError):
            engine._native._test_panic()
        assert engine.verify(
            fasta(), container="fasta"
        ).valid  # interpreter and engine continue
    else:
        # A release wheel must not carry the fault-injection entry point.
        assert not hasattr(engine._native, "_test_panic")


class NoRead1(io.BufferedIOBase):
    """A buffered reader whose read1 is the unsupported BufferedIOBase default."""

    def __init__(self, data):
        self._data = io.BytesIO(data)

    def readable(self):
        return True

    def read(self, size=-1):
        return self._data.read(size)


def test_validate_falls_back_to_read_without_read1():
    report = fht.Engine("python").validate(NoRead1(fasta()), container="fasta")
    assert report.valid, report.first_error()


# Decision of 2026-11-28 (option A): validate is header-only on every source,
# so a late FHR line after the body (R10) never changes a validate verdict;
# verify reads everything and reports it.
@pytest.mark.parametrize("transport", ["plain", "gzip"])
def test_validate_is_header_only_verify_catches_late_header(transport, tmp_path):
    import gzip

    data = fasta(body=b">s\n" + b"ACGT\n" * (1 << 20) + b";~genome: late\n")
    if transport == "gzip":
        data = gzip.compress(data)
    path = tmp_path / "x.fhr.fasta"
    path.write_bytes(data)
    engine = fht.Engine("python")
    sources = {
        "bytes": lambda: data,
        "bytearray": lambda: bytearray(data),
        "memoryview": lambda: memoryview(data),
        "str-path": lambda: str(path),
        "path": lambda: path,
        "file": lambda: io.BytesIO(data),
        "raw": lambda: open(path, "rb", buffering=0),
    }

    def run(operation, source):
        value = source()
        try:
            return getattr(engine, operation)(value, container="fasta")
        finally:
            if isinstance(value, io.IOBase):
                value.close()

    for name, source in sources.items():
        report = run("validate", source)
        assert report.valid, (name, report.first_error())
        report = run("verify", source)
        assert report.outcome == "invalid", name
        assert report.first_error().code == "R10.late-header", name
    for stop in (False, True):
        for operation in ("validate", "verify"):
            with engine.stream(operation, container="fasta") as stream:
                for start in range(0, len(data), 1 << 16):
                    if stream.feed(data[start : start + (1 << 16)]) and stop:
                        if operation == "validate":
                            break
                report = stream.finish()
            if operation == "validate":
                assert report.valid, (stop, report.first_error())
            else:
                assert report.first_error().code == "R10.late-header", stop


# specs/018: validate-whole frames and decodes the whole input as verify
# does, without the checksum layer or a digest: its framing and YAML outcome
# and metadata are verify's on every source.
def _outside_checksum(report):
    return (
        [
            (d.code, d.layer, d.message, d.header_line)
            for d in report.diagnostics
            if d.layer != "checksum" and d.code != "NOTRUN.required-layer"
        ],
        {k: v for k, v in report.layers.items() if k != "checksum"},
        report.metadata,
    )


def test_validate_whole_operation_names():
    assert fht.OPERATIONS == ("validate", "validate-whole", "verify")
    with pytest.raises(ValueError, match="'validate-whole'"):
        fht.Engine("python").stream("frame", container="fasta")


@pytest.mark.parametrize(
    "case",
    [
        "valid",
        "tampered",
        "late",
        "gzip-late",
        "gzip-crc",
        "gzip-truncated",
        "gzip-trailing",
    ],
)
def test_validate_whole_is_verify_without_the_checksum(case, tmp_path):
    import gzip

    good = fasta(body=b">s\n" + b"ACGT\n" * (1 << 18))
    late = fasta(body=b">s\n" + b"ACGT\n" * (1 << 18) + b";~genome: late\n")
    member = gzip.compress(good, mtime=0)
    data = {
        "valid": good,
        "tampered": good[:-3] + b"TT\n",
        "late": late,
        "gzip-late": gzip.compress(late),
        "gzip-crc": member[:-8] + bytes([member[-8] ^ 0xFF]) + member[-7:],
        "gzip-truncated": member[:-4],
        "gzip-trailing": member + b"x",
    }[case]
    path = tmp_path / "x"
    path.write_bytes(data)
    engine = fht.Engine("python")
    verify = engine.verify(data, container="fasta")
    expected = _outside_checksum(verify)
    reports = {
        "bytes": engine.validate_whole(data, container="fasta"),
        "bytearray": engine.validate_whole(bytearray(data), container="fasta"),
        "path": engine.validate_whole(path, container="fasta"),
        "file": engine.validate_whole(io.BytesIO(data), container="fasta"),
    }
    with engine.stream("validate-whole", container="fasta") as stream:
        for start in range(0, len(data), 1 << 16):
            stream.feed(data[start : start + (1 << 16)])
        reports["stream"] = stream.finish()
    for name, report in reports.items():
        assert _outside_checksum(report) == expected, name
        assert report.checksum is None, name
        assert report.layers["checksum"].status == "not-run", name
    if case in ("valid", "tampered"):
        assert all(r.valid for r in reports.values())
    else:
        assert not any(r.valid for r in reports.values())
    if case == "tampered":
        assert verify.first_error().code == "R3.checksum-mismatch"


def _outcome(call):
    try:
        return ("report", _outside_checksum(call()))
    except Exception as error:  # the same exception as verify's
        return ("error", type(error), str(error))


def test_validate_whole_reads_a_path_as_verify_does(tmp_path):
    """A path is opened and read as verify reads it: a directory's error, a
    missing file's, and a FIFO or device read to its end."""
    engine = fht.Engine("python")
    for path in (tmp_path, tmp_path / "missing", "/dev/null"):
        if path == "/dev/null" and not os.path.exists(path):
            continue
        whole = _outcome(lambda: engine.validate_whole(path, container="fasta"))
        verify = _outcome(lambda: engine.verify(path, container="fasta"))
        assert whole == verify, path
    if not hasattr(os, "mkfifo"):
        return
    data = fasta(body=b">s\n" + b"ACGT\n" * (1 << 16) + b";~genome: late\n")
    fifo = tmp_path / "fifo"
    os.mkfifo(fifo)

    def write():
        with open(fifo, "wb") as f:
            try:
                f.write(data)
            except BrokenPipeError:
                pass

    writer = threading.Thread(target=write)
    writer.start()
    report = engine.validate_whole(fifo, container="fasta")
    writer.join()
    assert _outside_checksum(report) == _outside_checksum(
        engine.verify(data, container="fasta")
    )
    assert report.first_error().code == "R10.late-header"


def test_validate_whole_file_object_stops_at_the_first_failure():
    """Later bytes cannot change a failed report, so a file object is not
    read further (as Engine::validate_whole_reader in Rust)."""

    class Source:
        def __init__(self):
            self.reads = 0

        def read(self, n):
            self.reads += 1
            if self.reads == 1:
                return fasta(body=b">s\nACGT\n;~genome: late\n")  # R10
            raise AssertionError("read after the failure")

    source = Source()
    report = fht.Engine("python").validate_whole(source, container="fasta")
    assert source.reads == 1
    assert report.first_error().code == "R10.late-header"


# Review of #280: a decimal `-0.0` is Python's `-0.0`, sign included, as
# PyYAML and json read it (its repr is a schema message's text).
def test_negative_zero_keeps_its_sign():
    import math

    engine = fht.Engine("python")
    for data, container in (
        (fhr_json('"x-value": -0.0'), "metadata-json"),
        ((FHR + PLACEHOLDER + "x-value: -0.0\n").encode(), "metadata-yaml"),
    ):
        report = engine.validate(data, container=container)
        got = report.metadata["x-value"]
        assert isinstance(got, float) and math.copysign(1.0, got) == -1.0
