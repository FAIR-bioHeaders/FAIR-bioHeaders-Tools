# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The W6 exports (ABI 0.5) through the installed binding: SeqCol digests,
the ``genomeReference`` D-08 comparison and the FHGM model checks.

Every entry of the three W6 manifests is projected field by field into the
canonical compact JSON that ``crates/fair-bioheaders-tools-capi/tests/
w6_abi.rs`` builds from the Rust API and the C symbols; its SHA-256 must
equal the committed ``w6-abi-projection.json``, so Python, C and Rust agree
entry by entry. The path, stream and in-memory forms must give the same
projection; arguments, labels and divergence markers are checked too."""

import base64
import gzip
import hashlib
import io
import json
import os
import sys
from pathlib import Path

import fair_bioheaders_tools as fht
import pytest
from conftest import ALLOWED_OMISSION, REPO, missing_corpus_allowed

#: Whether this platform's file systems store a name that is not UTF-8.
UNDECODABLE_FILE_NAMES = sys.platform.startswith("linux")

CORPUS = REPO / "crates/fair-bioheaders-tools/tests/corpus"
GOLDEN = json.loads((CORPUS / "w6-abi-projection.json").read_text())
ENVS = {"spec-34bbe21a": "FH_SPEC_34BBE21A", "spec-v060": "FH_SPEC_V060"}


def _resolve(rel, sha256):
    if rel.startswith("{REPO}/"):
        path = REPO / rel[len("{REPO}/") :]
    else:
        corpus, _, rest = rel[len("{CORP}/") :].partition("/")
        base = os.environ.get(ENVS[corpus])
        path = Path(base) / rest if base else None
    if path is None or not path.exists():
        if missing_corpus_allowed():
            return None
        pytest.fail(f"unresolvable {rel}: set FH_SPEC_34BBE21A/FH_SPEC_V060")
    data = path.read_bytes()
    assert hashlib.sha256(data).hexdigest() == sha256, f"{rel}: drift"
    return data


def _canonical(projection):
    return json.dumps(projection, separators=(",", ":"), ensure_ascii=False)


def _digest(projection):
    return hashlib.sha256(_canonical(projection).encode("utf-8")).hexdigest()


def _check(section, digests):
    want = GOLDEN[section]
    assert len(want) == len(digests), f"{section}: entry count"
    differ = [
        i
        for i, (w, d) in enumerate(zip(want, digests))
        if (d is not None and w != d)
        or (d is None and w is not None and not missing_corpus_allowed())
    ]
    assert (
        not differ
    ), f"{section}: projections differ from the golden file at {differ[:20]}"
    if any(d is None and w is not None for w, d in zip(want, digests)):
        pytest.skip(ALLOWED_OMISSION)


def _diag(d):
    if d is None:
        return None
    return [
        d.severity,
        d.code,
        d.rule,
        d.layer,
        d.header_line,
        d.byte_offset,
        d.byte_len,
        d.json_pointer,
        d.message,
    ]


def _raised(raised):
    if raised is None:
        return None
    return [raised["type"], raised["message"], raised["exact"]]


# ------------------------------------------------------------- SeqCol


def _seqcol(r):
    level1 = r.level1
    return {
        "status": r.status,
        "digest": r.digest,
        "level1": (
            None
            if level1 is None
            else [level1["names"], level1["lengths"], level1["sequences"]]
        ),
        "records": [list(rec) for rec in zip(r.names, r.lengths, r.sequences)],
        "warnings": list(r.warnings),
        "message": r.message,
        "diagnostic": _diag(r.diagnostic),
    }


def _bgzf(data, block):
    """BGZF, as w6_abi.rs writes it: gzip members of ``block`` input bytes
    with the ``BC`` extra field, then the empty EOF member."""
    import struct
    import zlib

    out = b""
    pieces = [data[i : i + block] for i in range(0, len(data), block)] + [b""]
    for piece in pieces:
        compressor = zlib.compressobj(6, zlib.DEFLATED, -15)
        body = compressor.compress(piece) + compressor.flush()
        size = 12 + 6 + len(body) + 8
        out += b"\x1f\x8b\x08\x04\x00\x00\x00\x00\x00\xff\x06\x00BC\x02\x00"
        out += struct.pack("<H", size - 1) + body
        out += struct.pack("<II", zlib.crc32(piece), len(piece))
    return out


def _seqcol_input(entry):
    if "input_base64" in entry:
        return base64.b64decode(entry["input_base64"])
    if "input_repeat" in entry:
        recipe = entry["input_repeat"]
        data = base64.b64decode(recipe["head"])
        data += base64.b64decode(recipe["unit"]) * recipe["times"]
        data += base64.b64decode(recipe["tail"])
        compression = recipe.get("compression")
        if compression == "gzip":
            return gzip.compress(data, compresslevel=1, mtime=0)
        if compression == "bgzf":
            return _bgzf(data, 65280)
        assert compression is None, compression
        return data
    return _resolve(entry["file"], entry["sha256"])


def test_seqcol_manifest_parity(engine, tmp_path):
    manifest = json.loads((CORPUS / "seqcol-parity.json").read_text())
    digests = []
    for i, entry in enumerate(manifest["entries"]):
        data = _seqcol_input(entry)
        if data is None:
            digests.append(None)
            continue
        result = engine.seqcol(data)
        projection = _seqcol(result)
        digests.append(_digest(projection))
        if i % 7 == 0:
            # A path, a stream and other buffers give the same result.
            path = tmp_path / f"in-{i}.fa"
            path.write_bytes(data)
            assert _seqcol(engine.seqcol(path)) == projection
            assert _seqcol(engine.seqcol(str(path))) == projection
            assert _seqcol(engine.seqcol(io.BytesIO(data))) == projection
            assert _seqcol(engine.seqcol(bytearray(data))) == projection
            assert _seqcol(engine.seqcol(memoryview(data))) == projection
            path.unlink()
    _check("seqcol", digests)


def test_seqcol_stops_at_the_seqcol_memory_bytes_limit():
    """A small gzip of one huge name or of many records is a limit rejection
    (not memory exhaustion), as in the C ABI and the Wasm module. The limit
    is seqcol_memory_bytes (ABI 0.7, specs/019), not in_memory_decompressed_bytes."""
    engine = fht.Engine("python", limits={"seqcol_memory_bytes": 1 << 20})
    memory = fht.Engine("python", limits={"in_memory_decompressed_bytes": 1 << 20})
    for data in (
        b">" + b"a" * (64 << 20) + b"\nACGT\n",
        b">r\nA\n" * 20_000,
    ):
        result = engine.seqcol(gzip.compress(data))
        assert result.status == "rejected"
        assert result.diagnostic.code == "LIMIT.seqcol-memory-bytes"
        assert result.diagnostic.layer == "framing"
        assert "seqcol_memory_bytes limit of 1048576 bytes" in result.diagnostic.message
        assert "raise the seqcol_memory_bytes limit" in result.diagnostic.message
        # A lowered in_memory_decompressed_bytes no longer bounds it.
        assert memory.seqcol(gzip.compress(data)).status == "computed"
    # Within the limit, and a whitespace run inside a sequence line (hashed
    # as read, not held) under the default limit.
    assert engine.seqcol(b">s\nACGT\n").status == "computed"
    spaced = fht.Engine("python").seqcol(
        gzip.compress(b">r\nA" + b" " * (64 << 20) + b"C\n")
    )
    assert spaced.status == "computed"
    assert spaced.lengths == ((64 << 20) + 2,)


#: Whether an address-space limit (RLIMIT_AS) is enforced here: Linux. It is
#: missing on Windows and not enforced on macOS.
ADDRESS_SPACE_LIMIT = sys.platform.startswith("linux")

#: A child that computes a SeqCol under an address-space limit of its current
#: size plus a headroom in MiB (none for a negative headroom), then lifts the
#: limit and computes again; it prints the outcome as JSON.
OUT_OF_MEMORY_CHILD = r"""
import json, sys
import fair_bioheaders_tools as fht
shape, headroom = sys.argv[1], int(sys.argv[2])
if shape == "records":
    data = b">aaaaaaaaaaaaaaaaaaaa\nACGT\n" * 3_500_000
else:
    data = (b">" + b"a" * (1 << 20) + b"\nACGT\n") * 400
engine = fht.Engine("python")
assert engine.seqcol(b">s\nACGT\n").status == "computed"
if headroom >= 0:
    import resource
    size = next(int(l.split()[1]) * 1024 for l in open("/proc/self/status") if l.startswith("VmSize"))
    resource.setrlimit(resource.RLIMIT_AS, (size + (headroom << 20), resource.RLIM_INFINITY))
try:
    outcome = {"status": engine.seqcol(data).status}
except MemoryError as e:
    outcome = {"error": "MemoryError", "message": str(e)}
if headroom >= 0:
    resource.setrlimit(resource.RLIMIT_AS, (resource.RLIM_INFINITY, resource.RLIM_INFINITY))
outcome["after"] = engine.seqcol(b">s\nACGT\n").status
print(json.dumps(outcome))
"""


@pytest.mark.parametrize(
    "shape, headroom, engine_ran_out",
    [
        # The engine's collection runs out: many records, long names.
        ("records", 150, True),
        ("names", 150, True),
        # Near where the collection fits but its conversion to Python
        # objects may not: MemoryError or computed, never an abort.
        ("records", 600, False),
        ("names", 450, False),
    ],
)
def test_seqcol_out_of_memory_is_memory_error(
    tmp_path, shape, headroom, engine_ran_out
):
    """Memory that runs out below the in-memory limit raises MemoryError (a
    condition of the machine, not a verdict about the file), in the engine
    or while the collection becomes Python objects; the engine still works.
    Where no address-space limit is enforced (not Linux), the same child
    computes the collection without one."""
    import subprocess

    if not ADDRESS_SPACE_LIMIT:
        headroom, engine_ran_out = -1, None

    child = subprocess.run(
        [sys.executable, "-c", OUT_OF_MEMORY_CHILD, shape, str(headroom)],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=600,
    )
    assert child.returncode == 0, child.stderr[-2000:]
    outcome = json.loads(child.stdout.strip().splitlines()[-1])
    assert outcome["after"] == "computed", outcome
    if engine_ran_out is None:
        assert outcome.get("status") == "computed", outcome
    elif engine_ran_out:
        assert outcome.get("error") == "MemoryError", outcome
        assert "memory ran out computing the sequence collection" in outcome["message"]
        assert "use a host with more memory" in outcome["message"]
    else:
        assert (
            outcome.get("error") == "MemoryError" or outcome.get("status") == "computed"
        ), outcome


def test_seqcol_paths_and_arguments(engine, tmp_path):
    fasta = b";~a: 1\n>chr1 desc\nacgt\n>chr2\nNN\n"
    expected = _seqcol(engine.seqcol(fasta))
    assert expected["records"] == [
        ["chr1", 4, expected["records"][0][2]],
        ["chr2", 2, expected["records"][1][2]],
    ]
    assert expected["records"][0][2].startswith("SQ.")
    # An undecodable file name, as str (surrogate escapes) and bytes PathLike.
    # Only Linux file systems store one (macOS refuses it, Windows names are
    # UTF-16).
    raw = os.fsencode(str(tmp_path)) + b"/x\xff.fa"
    if UNDECODABLE_FILE_NAMES:
        with open(raw, "wb") as stream:
            stream.write(fasta)
        assert _seqcol(engine.seqcol(os.fsdecode(raw))) == expected
    else:
        raw = os.fsencode(str(tmp_path / "x.fa"))
        with open(raw, "wb") as stream:
            stream.write(fasta)

    class BytesPath:
        def __fspath__(self):
            return raw

    assert _seqcol(engine.seqcol(BytesPath())) == expected
    assert _seqcol(engine.seqcol(gzip.compress(fasta))) == expected
    # BGZF with several members, as bytes and as a streamed path.
    assert _seqcol(engine.seqcol(_bgzf(fasta, 3))) == expected
    bgz = tmp_path / "x.fa.bgz"
    bgz.write_bytes(_bgzf(fasta, 3))
    assert _seqcol(engine.seqcol(bgz)) == expected
    # A directory, as Python's open() and read() report it.
    with pytest.raises(OSError) as caught:
        engine.seqcol(tmp_path)
    if sys.platform.startswith("linux"):
        assert isinstance(caught.value, IsADirectoryError)
        assert caught.value.filename == str(tmp_path)
        assert caught.value.errno is not None
    with pytest.raises(FileNotFoundError) as caught:
        engine.seqcol(tmp_path / "missing.fa")
    assert caught.value.filename == str(tmp_path / "missing.fa")
    with pytest.raises(TypeError):
        engine.seqcol(12)
    with pytest.raises(ValueError):
        engine.seqcol(memoryview(b"abcd")[::2])
    rejected = engine.seqcol(b">s\nACGT\n;~a: 1\n")
    assert rejected.status == "rejected" and rejected.digest is None
    assert rejected.diagnostic.code.startswith("R10")
    latin1 = engine.seqcol(b">s\nAC\xe9GT\n")
    assert latin1.status == "not-utf8"
    assert latin1.message == "stream did not contain valid UTF-8"
    lone = engine.seqcol(b">s\rACGT\n")
    assert lone.status == "computed" and len(lone.warnings) == 1

    class Broken(io.RawIOBase):
        def readable(self):
            return True

        def read(self, n=-1):
            raise OSError("broken source")

    with pytest.raises(OSError, match="broken source"):
        engine.seqcol(Broken())


# ------------------------------------------------------------- D-08


def _genome(r):
    return {
        "status": r.status,
        "match": r.match,
        "detail": r.detail,
        "matched": list(r.matched),
        "raised": _raised(r.raised),
        "diagnostic": _diag(r.diagnostic),
    }


def _genomes(manifest, entry):
    out = []
    for label in entry["parents"]:
        corpus = (entry.get("corpus") or {}).get(label)
        if corpus is not None:
            data = _resolve(corpus["file"], corpus["sha256"])
            if data is None:
                return None
        else:
            data = base64.b64decode(manifest["genomes"][label.rsplit("/", 1)[-1]])
        out.append((label, data))
    return out


def test_genome_reference_manifest_parity(engine, tmp_path, monkeypatch):
    manifest = json.loads((CORPUS / "genome-reference-parity.json").read_text())
    monkeypatch.chdir(tmp_path)
    digests = []
    for i, entry in enumerate(manifest["entries"]):
        genomes = _genomes(manifest, entry)
        if genomes is None:
            digests.append(None)
            continue
        reference = manifest["references"][entry["reference"]]
        result = engine.genome_reference_result(reference, genomes)
        projection = _genome(result)
        digests.append(_digest(projection))
        assert result.exact == (result.status == "report")
        relative = all(
            not label.startswith(("/", "{")) and ".." not in label.split("/")
            for label, _ in genomes
        )
        if relative:
            # The same genomes as files at their labels, read by path: the
            # engine reads them in chunks (ABI 0.6).
            for label, data in genomes:
                Path(label).parent.mkdir(parents=True, exist_ok=True)
                Path(label).write_bytes(data)
            paths = [label for label, _ in genomes]
            assert (
                _genome(engine.genome_reference_result(reference, paths)) == projection
            )
            assert (
                _genome(
                    engine.genome_reference_result(reference, [Path(p) for p in paths])
                )
                == projection
            )
    _check("genome_reference", digests)


GENOME_MANIFEST = json.loads((CORPUS / "genome-reference-parity.json").read_text())
#: An FHR genome recording accession GCF_000001405.40 and a seqcol_id.
GENOME = base64.b64decode(GENOME_MANIFEST["genomes"]["acc-match.fhr.fa"])


def test_genome_reference_labels_and_arguments(engine, tmp_path):
    reference = GENOME_MANIFEST["references"][0]
    plain = engine.genome_reference_result(reference, [("g.fa", GENOME)])
    assert (plain.match, plain.detail, plain.matched) == ("matched", "g.fa", (0,))
    # An undecodable label keeps its surrogate escapes in the detail
    # (Windows has no such names: its file system encoding is strict).
    odd = "g\udcff.fa"
    result = engine.genome_reference_result(reference, [(odd, GENOME)])
    assert result.status == plain.status and result.match == plain.match
    assert result.detail == plain.detail.replace("g.fa", odd)
    assert result.matched == plain.matched
    # bytes and PathLike labels, and bytes paths.
    assert engine.genome_reference_result(reference, [(b"g.fa", GENOME)]) == plain
    path = tmp_path / "g.fa"
    path.write_bytes(GENOME)
    by_path = engine.genome_reference_result(reference, [path])
    assert by_path.detail == plain.detail.replace("g.fa", str(path))
    # A path with an undecodable name is read whole first (its label is a
    # placeholder, checked against the bytes), with the same result.
    if UNDECODABLE_FILE_NAMES:
        odd_path = os.path.join(os.fsencode(tmp_path), b"g\xff.fa")
        with open(odd_path, "wb") as stream:
            stream.write(GENOME)
        for given in (odd_path, os.fsdecode(odd_path)):
            got = engine.genome_reference_result(reference, [given])
            assert got.detail == plain.detail.replace("g.fa", os.fsdecode(odd_path))
            assert (got.status, got.match, got.matched) == (
                plain.status,
                plain.match,
                plain.matched,
            )
    # A FIFO genome is opened once and read whole from that open (only
    # regular files go to the engine by path), with a buffer genome beside
    # it: the writer is never cut off and the result is the buffer one.
    if hasattr(os, "mkfifo"):
        import threading

        fifo = tmp_path / "fifo.fa"
        os.mkfifo(fifo)
        big = b">big\n" + b"ACGT" * (8 << 20) + b"\n"

        def write():
            with open(fifo, "wb") as stream:
                stream.write(GENOME)

        writer = threading.Thread(target=write)
        writer.start()
        got = engine.genome_reference_result(reference, [("big.fa", big), fifo])
        writer.join(timeout=60)
        assert not writer.is_alive()
        want = engine.genome_reference_result(
            reference, [("big.fa", big), (str(fifo), GENOME)]
        )
        assert got == want and got.match == "matched"
    # A directory with a readable name raises as open() does.
    directory = tmp_path / "dir.fa"
    directory.mkdir()
    with pytest.raises(OSError):
        engine.genome_reference_result(reference, [directory])
    # A name the reference does not read is never opened.
    unread = engine.genome_reference_result(reference, [tmp_path / "missing.txt"])
    assert unread.match == "not checked"
    # A missing readable name raises OSError, as the reference does...
    with pytest.raises(FileNotFoundError):
        engine.genome_reference_result(reference, [path, tmp_path / "missing.fa"])
    # ...unless a genome before it already makes the reference raise.
    bad = tmp_path / "bad.fa"
    bad.write_bytes(b">s\nA\n;~late: 1\n")
    first = engine.genome_reference_result(reference, [bad, tmp_path / "missing.fa"])
    assert first.status == "raised" and first.raised["type"] == "ValueError"
    # The reference value travels as strict JSON.
    for value, error in [
        ({1: "x"}, TypeError),
        ({"a": (1, 2)}, TypeError),
        ({"a": float("nan")}, ValueError),
        ({"a": float("inf")}, ValueError),
        ({"a": "\ud800"}, ValueError),
        ({"a": b"x"}, TypeError),
    ]:
        with pytest.raises(error):
            engine.genome_reference_result(value, [("g.fa", GENOME)])
    # A reader limit in the value is the comparison's "limit" status, as a
    # genome's is.
    deep = []
    for _ in range(200):  # past the engine's YAML depth limit (64)
        deep = [deep]
    limited = engine.genome_reference_result(deep, [("g.fa", GENOME)])
    assert limited.status == "limit" and limited.diagnostic.code.startswith("LIMIT.")
    # Any root value is accepted; a str has no .get in the reference.
    raised = engine.genome_reference_result("GCF_1", [("g.fa", GENOME)])
    assert raised.status == "raised" and raised.raised["type"] == "AttributeError"
    assert engine.genome_reference_result(reference).match == "not checked"


# ------------------------------------------------------------- FHGM


def _fhgm(r):
    report = r.report
    if report is not None:
        report = {
            "label": report["label"],
            "contract": _canonical(report["contract"]),
            "model": report["model"],
            "header": report["header"],
            "checksum": report["checksum"],
            "feature": report["feature"],
            "feature_reason": report["feature_reason"],
            "rule": report["rule"],
            "reason": report["reason"],
            "base": report["base"],
            "base_sha256": report["base_sha256"],
            "records": report["records"],
            "history": report["history"],
            "disclosure": report["disclosure"],
            "rules": [
                [k, v["status"], v["reason"]] for k, v in report["rules"].items()
            ],
            "snapshots": [
                [
                    s["subject"],
                    [[k, v["status"], v["reason"]] for k, v in s["rules"].items()],
                ]
                for s in report["snapshots"]
            ],
            "pointers": [
                [p["modelId"], p["verdict"], p["detail"]] for p in report["pointers"]
            ],
            "warnings": list(report["warnings"]),
            "text": "\n".join(report["lines"]),
        }
    return {
        "status": r.status,
        "report": report,
        "inexact": list(r.inexact),
        "divergences": list(r.divergences),
        "message": r.message,
        "raised": _raised(r.raised),
        "diagnostic": _diag(r.diagnostic),
    }


def _blob(manifest, digest):
    data = gzip.decompress(base64.b64decode(manifest["blobs"][digest]))
    assert hashlib.sha256(data).hexdigest() == digest
    return data


def _contract(selection):
    """The reference's BIOHEADERS_FHGM_CONTRACT reading, or None (refused)."""
    requested = (selection or "").strip()
    if requested == "draft":
        return "draft"
    return "native" if requested in ("", "0.1") else None


def test_fhgm_manifest_parity(engine, tmp_path):
    manifest = json.loads((CORPUS / "fhgm-parity.json").read_text())
    digests = []
    exact = marked = 0
    for i, entry in enumerate(manifest["entries"]):
        contract = _contract(entry["contract"])
        if contract is None:
            digests.append(None)
            continue
        enabled = (entry["enabled"] or "").strip().lower() in ("1", "true", "yes", "on")
        data = _blob(manifest, entry["input"])
        prior = [_blob(manifest, d) for d in entry["predecessors"]]
        result = engine.fhgm_check_models(
            data, prior, enabled=enabled, contract=contract
        )
        projection = _fhgm(result)
        digests.append(_digest(projection))
        exact += result.exact
        marked += bool(result.divergences)
        if i % 11 == 0:
            carrier = tmp_path / "carrier.gff3"
            carrier.write_bytes(data)
            paths = []
            for k, p in enumerate(prior):
                paths.append(tmp_path / f"prior-{k}.gff3")
                paths[-1].write_bytes(p)
            again = engine.fhgm_check_models(
                str(carrier), tuple(paths), enabled=enabled, contract=contract
            )
            assert _fhgm(again) == projection
            assert (
                _fhgm(
                    engine.fhgm_check_models(
                        bytearray(data), iter(prior), enabled=enabled, contract=contract
                    )
                )
                == projection
            )
    assert exact > 1000 and marked > 0, (exact, marked)
    _check("fhgm", digests)


def test_fhgm_arguments(engine):
    closed = engine.fhgm_check_models(b"##gff-version 3\n")
    assert closed.status == "lane" and not closed.exact
    assert "BIOHEADERS_EXPERIMENTAL_FHGM=1" in closed.message
    report = engine.fhgm_check_models(b"##gff-version 3\n", enabled=True)
    assert report.status == "report"
    assert report.report["feature"] == "not-run"
    assert list(report.report["rules"]) == [f"K{n}" for n in range(1, 7)]
    assert report.report["contract"]["modelContractVersion"] == "0.1"
    draft = engine.fhgm_check_models(
        b"##gff-version 3\n", enabled=True, contract="draft"
    )
    assert len(draft.report["warnings"]) == 1
    with pytest.raises(ValueError, match="unknown FHGM contract"):
        engine.fhgm_check_models(b"", enabled=True, contract="0.1")
    with pytest.raises(TypeError):
        engine.fhgm_check_models(5)
    with pytest.raises(TypeError):
        engine.fhgm_check_models(b"", [5])
    # The gate is a bool: "0" or 1 never opens the lane by truthiness.
    for gate in ("0", "1", 1, None):
        with pytest.raises(TypeError):
            engine.fhgm_check_models(b"##gff-version 3\n", enabled=gate)


def test_fhgm_unicode_repr_mark(engine, monkeypatch):
    """``unicode-repr`` counts only where this interpreter's Unicode version
    differs from the engine's table's."""
    assert fht.PY_UNICODE_VERSION == "15.1.0"
    manifest = json.loads((CORPUS / "fhgm-parity.json").read_text())
    entry = next(
        e
        for e in manifest["entries"]
        if e["id"] == "mutation/repr-duplicate-id-1fae8@0.1"
    )
    result = engine.fhgm_check_models(
        _blob(manifest, entry["input"]), enabled=True, contract="native"
    )
    assert result.status == "report" and result.divergences == ("unicode-repr",)
    monkeypatch.setattr(fht.unicodedata, "unidata_version", fht.PY_UNICODE_VERSION)
    assert result.exact and result.effective_divergences == ()
    monkeypatch.setattr(fht.unicodedata, "unidata_version", "13.0.0")
    assert not result.exact and result.effective_divergences == ("unicode-repr",)


def test_fhgm_marked_raise(engine):
    """A raise after a divergence carries its marks (the reference reports)."""
    manifest = json.loads((CORPUS / "fhgm-parity.json").read_text())
    entry = next(
        e
        for e in manifest["entries"]
        if e["id"] == "mutation/carrier-nel-then-unreadable@0.1"
    )
    result = engine.fhgm_check_models(
        _blob(manifest, entry["input"]),
        [_blob(manifest, d) for d in entry["predecessors"]],
        enabled=True,
    )
    assert result.status == "raised" and result.divergences == ("ecma-whitespace",)
    assert not result.exact


def test_fhgm_python_number_mark(engine):
    """A number Python's float reads as another value is marked (review of
    Tools-Python #30); one whose ``repr`` is the exact value is not."""
    manifest = json.loads((CORPUS / "fhgm-parity.json").read_text())
    entries = {e["id"]: e for e in manifest["entries"]}

    def run(name):
        entry = entries[f"mutation/{name}@0.1"]
        return engine.fhgm_check_models(
            _blob(manifest, entry["input"]),
            [_blob(manifest, d) for d in entry["predecessors"]],
            enabled=True,
        )

    for name in (
        "number-single-excess-precision",
        "number-total-overflow",
        "number-free-inf",
        "number-int-decimal-4301",
        "number-int-hex-3572",
        "number-prior-underflow",
    ):
        result = run(name)
        assert "python-number" in result.divergences, name
        assert not result.exact, name
    for name in (
        "number-free-one-tenth",
        "number-total-max-finite",
        "number-int-decimal-4300",
    ):
        result = run(name)
        assert result.divergences == () and result.exact, name


def test_fhgm_bundle():
    """The engine's copy of each FHGM lane: the registry entry and the
    SHA-256 of each file it names, which match the rows."""
    registry = json.loads(
        (
            REPO / "crates/fair-bioheaders-tools-bundles/data/fhgm/registry.json"
        ).read_text()
    )
    for contract, key in (("native", "modelContracts"), ("draft", "drafts")):
        bundle = fht.fhgm_bundle(contract)
        assert bundle["contract"] == contract
        entry = registry[key]["FHGM"]
        assert bundle["entry"] == entry
        rows = list(entry["files"].values()) + list(entry["bases"])
        assert {row["file"]: row["sha256"] for row in rows} == bundle["sha256"]
    assert fht.fhgm_bundle() == fht.fhgm_bundle("native")
    with pytest.raises(ValueError):
        fht.fhgm_bundle("0.1")
    with pytest.raises(TypeError):
        fht.fhgm_bundle(None)


ENGINE_REFUSES = {"flow-question-adjacent.fhr.fa"}


def test_parent_reference_views(engine):
    """Each parent row carries the reference reader's view of the same bytes
    (ABI 0.5): every pooled file of the D-08 manifest reads as
    ``cli._parent`` read it."""
    manifest = json.loads((CORPUS / "genome-reference-parity.json").read_text())
    pool = {label: base64.b64decode(b) for label, b in manifest["genomes"].items()}
    target = pool["match.fhr.fa"]
    checked = refused = 0
    for label, expected in manifest["reads"].items():
        container = fht.container_for_name(label)
        if container is None:
            continue
        report = engine.verify_parent_links(target, [(label, pool[label], container)])
        view = report.parents[0].reference
        assert isinstance(view, fht.ParentReference)
        if label in ENGINE_REFUSES:
            # PyYAML reads this flow collection as other values; the engine
            # refuses it inexactly, so a caller falls back.
            assert view.status == "raised" and not view.exact, label
            continue
        if "raises" in expected:
            assert view.status == "raised", label
            if view.exact:
                assert view.message == expected["raises"]["message"], label
            continue
        computed, found, reason, metadata = expected["parent"]
        if computed is None:
            refused += 1
            assert view.status == "unread" and view.checksum is None, label
            if view.exact:
                assert view.reason == reason, label
        else:
            assert view.status == "read", label
            assert (view.checksum, view.header_type) == (computed, found), label
            assert json.loads(json.dumps(view.metadata)) == metadata, label
        checked += 1
    assert checked >= 30 and refused >= 12


def test_abi_is_0_8():
    assert fht.ABI_VERSION == "0.8"


def test_seqcol_memory_bytes_limit_default_boundary_and_raise():
    """seqcol_memory_bytes (ABI 0.7, specs/019): 2 GiB by default, lowered with
    ``limits`` and raised with ``raise_limits``; at the boundary of 1,000
    one-byte names (1,024 + 1,000 x 258 + 8 bytes) computed, one byte less
    rejected. It bounds nothing but the collection."""
    default = fht.Engine("python")
    assert default.provenance["limits_applied"]["seqcol_memory_bytes"] == (
        1 << 31,
        False,
    )
    with pytest.raises(ValueError, match="seqcol_memory_bytes"):
        fht.Engine("python", limits={"seqcol_memory_bytes": (1 << 31) + 1})
    raised = fht.Engine("python", raise_limits={"seqcol_memory_bytes": 3 << 30})
    assert raised.provenance["limits_applied"]["seqcol_memory_bytes"] == (3 << 30, True)
    records = b">r\nA\n" * 1_000
    fits = 1024 + 1_000 * (256 + 2) + 8
    for data in (records, gzip.compress(records)):
        at = fht.Engine("python", limits={"seqcol_memory_bytes": fits}).seqcol(data)
        assert at.status == "computed" and len(at.names) == 1_000
        below = fht.Engine("python", limits={"seqcol_memory_bytes": fits - 1}).seqcol(
            data
        )
        assert below.status == "rejected"
        assert below.diagnostic.code == "LIMIT.seqcol-memory-bytes"
        assert f"seqcol_memory_bytes limit of {fits - 1} bytes at record 1000" in (
            below.diagnostic.message
        )
    # A tiny seqcol_memory_bytes changes no verify report.
    tiny = fht.Engine("python", limits={"seqcol_memory_bytes": 1})
    fasta = b";~a: 1\n>s\nACGT\n"
    a = tiny.verify(fasta, container="fasta")
    b = default.verify(fasta, container="fasta")
    assert a.outcome == b.outcome
    assert a.diagnostics == b.diagnostics
    # in_memory_decompressed_bytes still bounds the FHR header lines the
    # strip stage holds before the collection starts.
    header = b"".join(b";~key%d: %s\n" % (i, b"v" * 40) for i in range(600))
    small = fht.Engine("python", limits={"in_memory_decompressed_bytes": 64 << 10})
    result = small.seqcol(header + b">s\nACGT\n")
    assert result.status == "rejected"
    assert result.diagnostic.code == "LIMIT.in-memory-decompressed-bytes"
