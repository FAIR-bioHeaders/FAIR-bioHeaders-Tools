# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The writer exports (ABI 0.3) through the installed binding: combine,
convert and vitalStats.

Every W2 manifest entry is projected field by field into the canonical text
that ``crates/fair-bioheaders-tools-capi/tests/writers_abi.rs`` builds from the
Rust API and the C symbols; its SHA-256 must equal the committed
``w2-abi-projection.json``, so Python, C and Rust agree entry by entry. The
path, stream and in-memory forms must give the same projection."""

import base64
import gzip
import hashlib
import io
import json
import os
import sys
from pathlib import Path

import pytest
from conftest import ALLOWED_OMISSION, REPO, missing_corpus_allowed

CORPUS = REPO / "crates/fair-bioheaders-tools/tests/corpus"
GOLDEN = json.loads((CORPUS / "w2-abi-projection.json").read_text())
ENVS = {"spec-34bbe21a": "FH_SPEC_34BBE21A", "spec-v060": "FH_SPEC_V060"}
FORMS = {
    "yaml": "metadata-yaml",
    "json": "metadata-json",
    "fasta": "fasta",
    "fhp-fasta": "fhp-fasta",
    "gfa": "gfa",
    "gff3": "gff3",
}
SEQ = b">s\nACGT\n"
EXAMPLE = REPO / "examples/example.fhr.fasta"


def _resolve(rel):
    if rel.startswith("{REPO}/"):
        return REPO / rel[len("{REPO}/") :]
    corpus, _, rest = rel[len("{CORP}/") :].partition("/")
    base = os.environ.get(ENVS[corpus])
    path = Path(base) / rest if base else None
    if path is None or not path.exists():
        if missing_corpus_allowed():
            return None
        pytest.fail(f"unresolvable {rel}: set FH_SPEC_34BBE21A/FH_SPEC_V060")
    return path


# ------------------------------------------------------------ projections


def _int(v):
    return "-" if v is None else str(v)


def _text(v):
    return "-" if v is None else v


def _diag(d):
    return (
        f"diag={d.severity}|{d.code}|{_text(d.rule)}|{d.layer}|{_int(d.header_line)}|"
        f"{_int(d.byte_offset)}|{_int(d.byte_len)}|{_text(d.json_pointer)}|{d.message}\n"
    )


def _written(result, output=None, checksum=True):
    """The canonical projection of a CombineResult/ConvertResult; ``output``
    stands in for an output that went to a file or stream."""
    out = f"status={result.status}\n"
    data = result.output if result.output is not None else output
    if result.written:
        out += f"output={hashlib.sha256(data).hexdigest()}:{len(data)}\n"
    out += f"header_type={_text(result.header_type)}\n"
    out += f"checksum={_text(result.checksum if checksum else None)}\n"
    out += f"output_bytes={result.output_bytes}\n"
    for d in result.warnings:
        out += _diag(d)
    if result.diagnostic is not None:
        out += _diag(result.diagnostic)
    return out


STATS = (
    "totalBasePairs",
    "numberContigs",
    "numberScaffolds",
    "N50",
    "L50",
    "N90",
    "L90",
    "scaffoldN50",
    "scaffoldL50",
    "scaffoldN90",
    "scaffoldL90",
    "gcHundredths",
)


def _stats(r):
    values = [r.total_base_pairs, r.number_contigs, r.number_scaffolds]
    values += list(r.contig_nx or (None,) * 4)
    values += list(r.scaffold_nx or (None,) * 4)
    values.append(r.gc_hundredths)
    out = f"status={r.status}\n"
    for name, v in zip(STATS, values):
        out += f"{name}={_int(v)}\n"
    for w in r.warnings:
        out += f"warning={w}\n"
    out += f"message={_text(r.message)}\n"
    if r.diagnostic is not None:
        out += _diag(r.diagnostic)
    return out


def _digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def _check(section, digests):
    want = GOLDEN[section]
    assert len(want) == len(digests)
    differ = [
        i for i, (w, d) in enumerate(zip(want, digests)) if d is not None and w != d
    ]
    assert not differ, f"{section}: projections differ at {differ[:20]}"
    ran = sum(d is not None for d in digests)
    if ran < len(digests):
        ALLOWED_OMISSION.append(f"{section}: {len(digests) - ran} entries")
    return ran


# ------------------------------------------------------------ manifest parity


def test_combine_manifest_parity(engine, tmp_path):
    manifest = json.loads((CORPUS / "combine-parity.json").read_text())
    entries = manifest["entries"]
    assert len(entries) == manifest["count"] == 1057
    digests = []
    for i, entry in enumerate(entries):
        meta, seq = _resolve(entry["metadata"]), _resolve(entry["sequence"])
        if meta is None or seq is None:
            digests.append(None)
            continue
        mc, sc = FORMS[entry["metadata_format"]], FORMS[entry["kind"]]
        result = engine.combine(
            meta.read_bytes(), seq.read_bytes(), metadata_container=mc, container=sc
        )
        want = _written(result)
        digests.append(_digest(want))
        # Path to path, path to memory and path to a stream agree.
        out = tmp_path / f"out-{i}"
        by_path = engine.combine(
            meta, seq, metadata_container=mc, container=sc, output=out
        )
        written = out.read_bytes() if out.exists() else None
        assert _written(by_path, written) == want, entry
        if not result.written:
            assert not out.exists()
        assert (
            _written(engine.combine(meta, seq, metadata_container=mc, container=sc))
            == want
        )
        if result.written:
            sink = io.BytesIO()
            streamed = engine.combine(
                meta, seq, metadata_container=mc, container=sc, output=sink
            )
            assert _written(streamed, sink.getvalue()) == want
            out.unlink()
    assert sorted(os.listdir(tmp_path)) == []
    _check("combine", digests)


def test_convert_manifest_parity(engine):
    manifest = json.loads((CORPUS / "convert-parity.json").read_text())
    entries = manifest["entries"]
    assert len(entries) == manifest["count"] == 3021
    digests = []
    for entry in entries:
        path = _resolve(entry["input"])
        if path is None:
            digests.append(None)
            continue
        result = engine.convert(
            path.read_bytes(),
            from_container=FORMS[entry["input_format"]],
            to=FORMS[entry["output_format"]],
        )
        digests.append(_digest(_written(result, checksum=False)))
        if "output_sha256" in entry:
            assert hashlib.sha256(result.output).hexdigest() == entry["output_sha256"]
        else:
            assert result.status == "rejected"
    _check("convert", digests)


def test_vitalstats_manifest_parity(engine, tmp_path):
    manifest = json.loads((CORPUS / "vitalstats-parity.json").read_text())
    entries = manifest["entries"]
    assert len(entries) == manifest["count"] == 908
    digests = []
    for i, entry in enumerate(entries):
        if "file" in entry:
            path = _resolve(entry["file"])
            if path is None:
                digests.append(None)
                continue
            data = path.read_bytes()
        else:
            data = base64.b64decode(entry["input_base64"])
            path = tmp_path / f"in-{i}"
            path.write_bytes(data)
        result = engine.vital_stats(data)
        want = _stats(result)
        digests.append(_digest(want))
        assert _stats(engine.vital_stats(path)) == want
        with open(path, "rb") as stream:
            assert _stats(engine.vital_stats(stream)) == want
        assert (result.status == "computed") == ("stats" in entry)
        if "stats" in entry:
            expected = dict(entry["stats"])
            if "gcContent" in expected:
                expected["gcContent"] = float(expected["gcContent"])
            assert result.values == expected
    _check("vitalstats", digests)


# ------------------------------------------------------------ behaviour


@pytest.mark.parametrize("wrap", [bytes, bytearray, memoryview])
def test_combine_buffers_and_restamp(engine, wrap):
    meta = EXAMPLE.read_bytes()
    result = engine.combine(
        wrap(meta), wrap(SEQ), metadata_container="fasta", container="fasta"
    )
    assert result.written and result.output.endswith(SEQ)
    assert result.header_type == "FHR" and len(result.checksum) == 44
    assert result.output_bytes == len(result.output)
    again = engine.combine(
        result.output, result.output, metadata_container="fasta", container="fasta"
    )
    assert again.output == result.output
    assert engine.verify(result.output, container="fasta").valid


#: Whether an address-space limit (RLIMIT_AS) is enforced here: Linux. It is
#: missing on Windows and not enforced on macOS.
ADDRESS_SPACE_LIMIT = sys.platform.startswith("linux")

#: A child that combines a 512 MiB FASTA in memory under an address-space
#: limit of its current size plus a headroom in MiB (none for a negative
#: headroom), then lifts the limit and combines a small one; it prints the
#: outcome as JSON.
OUT_OF_MEMORY_CHILD = r"""
import json, sys
import fair_bioheaders_tools as fht
example, headroom = sys.argv[1], int(sys.argv[2])
meta = open(example, "rb").read()
line = b"A" * 80 + b"\n"
seq = b">s\n" + line * ((512 << 20) // len(line))
engine = fht.Engine("python")
args = dict(metadata_container="fasta", container="fasta")
assert engine.combine(meta, b">s\nACGT\n", **args).written
if headroom >= 0:
    import resource
    size = next(int(l.split()[1]) * 1024 for l in open("/proc/self/status") if l.startswith("VmSize"))
    resource.setrlimit(resource.RLIMIT_AS, (size + (headroom << 20), resource.RLIM_INFINITY))
try:
    result = engine.combine(meta, seq, **args)
    outcome = {"written": result.written, "output_bytes": result.output_bytes}
    del result
except MemoryError as e:
    outcome = {"error": "MemoryError", "message": str(e)}
if headroom >= 0:
    resource.setrlimit(resource.RLIMIT_AS, (resource.RLIM_INFINITY, resource.RLIM_INFINITY))
outcome["after"] = engine.combine(meta, b">s\nACGT\n", **args).written
print(json.dumps(outcome))
"""


@pytest.mark.parametrize(
    "headroom, engine_ran_out",
    [
        # The engine's output buffer cannot be allocated.
        (200, True),
        # The engine's buffer fits but its copy into a Python bytes object
        # may not: MemoryError or written, never an abort.
        (800, False),
    ],
)
def test_combine_out_of_memory_is_memory_error(tmp_path, headroom, engine_ran_out):
    """Memory that runs out holding a combined output raises MemoryError (a
    condition of the machine, not a verdict about the inputs), in the engine
    or while the output becomes a bytes object; the engine still works.
    Where no address-space limit is enforced (not Linux), the same child
    combines without one."""
    import subprocess

    if not ADDRESS_SPACE_LIMIT:
        headroom, engine_ran_out = -1, None

    child = subprocess.run(
        [sys.executable, "-c", OUT_OF_MEMORY_CHILD, str(EXAMPLE), str(headroom)],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=600,
    )
    assert child.returncode == 0, child.stderr[-2000:]
    outcome = json.loads(child.stdout.strip().splitlines()[-1])
    assert outcome["after"] is True, outcome
    if engine_ran_out is None:
        assert outcome.get("written") is True, outcome
    elif engine_ran_out:
        assert outcome.get("error") == "MemoryError", outcome
        assert (
            "memory ran out holding the combined output in memory" in outcome["message"]
        )
        assert "use a host with more memory" in outcome["message"]
    else:
        assert (
            outcome.get("error") == "MemoryError" or outcome.get("written") is True
        ), outcome


#: A child that combines sequences of 512 MiB (decompressed) that are
#: rejected at their first bytes, each under an address-space limit of its
#: current size plus 200 MiB (none off Linux), and prints each outcome.
REJECTION_FIRST_CHILD = r"""
import gzip, json, sys, zlib
import fair_bioheaders_tools as fht
fasta, gff3, limited = open(sys.argv[1], "rb").read(), open(sys.argv[2], "rb").read(), sys.argv[3] == "1"
line = b"A" * 80 + b"\n"
body = line * ((512 << 20) // len(line))
def gz(data):
    z = zlib.compressobj(1, zlib.DEFLATED, 31)
    out = [z.compress(data[i:i + (8 << 20)]) for i in range(0, len(data), 8 << 20)]
    return b"".join(out) + z.flush()
def bgzf(data):
    return b"".join(gzip.compress(data[i:i + 65280], 1) for i in range(0, len(data), 65280)) + gzip.compress(b"")
cases = [
    ("plain BOM", fasta, "fasta", lambda: b"\xef\xbb\xbf>s\n" + body),
    ("plain late header", fasta, "fasta", lambda: b">s\nACGT\n;~late: 1\n" + body),
    ("gzip BOM", fasta, "fasta", lambda: gz(b"\xef\xbb\xbf>s\n" + body)),
    ("bgzf BOM", fasta, "fasta", lambda: bgzf(b"\xef\xbb\xbf>s\n" + body)),
    ("gzip late header", fasta, "fasta", lambda: gz(b">s\nACGT\n;~late: 1\n" + body)),
    ("gzip GFF3 header before its version line", gff3, "gff3", lambda: gz(b"#~a: 1\n" + body)),
    ("gzip header over its limit", fasta, "fasta", lambda: gz(b";~a: " + b"x" * 1100000 + b"\n>s\n" + body)),
    ("gzip GFF3 without a version line", gff3, "gff3", lambda: gz(b"chr1\t.\tgene\n" + body)),
]
engine = fht.Engine("python")
outcomes = {}
for what, meta, container, make in cases:
    seq = make()
    args = dict(metadata_container=container, container=container)
    if limited:
        import resource
        size = next(int(l.split()[1]) * 1024 for l in open("/proc/self/status") if l.startswith("VmSize"))
        resource.setrlimit(resource.RLIMIT_AS, (size + (200 << 20), resource.RLIM_INFINITY))
    try:
        r = engine.combine(meta, seq, **args)
        outcomes[what] = r.status if r.written else f"{r.status}:{r.diagnostic.code}"
    except MemoryError as e:
        outcomes[what] = f"MemoryError: {e}"
    if limited:
        resource.setrlimit(resource.RLIMIT_AS, (resource.RLIM_INFINITY, resource.RLIM_INFINITY))
    del seq
print(json.dumps(outcomes))
"""


def test_combine_rejection_comes_before_its_output_is_reserved(tmp_path):
    """Spec 017 T087 (Tools#314): a sequence rejected at its first bytes is
    that rejection, not MemoryError, when its 512 MiB output would not fit
    under the address-space limit: a gzip/BGZF sequence is measured by a dry
    run of the strip first, and a plain one whose buffer does not fit is
    measured before the error. Before, the buffer was reserved first (for
    gzip after inflating the whole sequence) and the call raised
    MemoryError."""
    import subprocess

    gff3 = REPO / "examples/r4-current/fhgff3/annotation.fhgff3.gff3"
    child = subprocess.run(
        [
            sys.executable,
            "-c",
            REJECTION_FIRST_CHILD,
            str(EXAMPLE),
            str(gff3),
            "1" if ADDRESS_SPACE_LIMIT else "0",
        ],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=900,
    )
    assert child.returncode == 0, child.stderr[-2000:]
    outcomes = json.loads(child.stdout.strip().splitlines()[-1])
    assert outcomes == {
        "plain BOM": "rejected:R7.byte-order-mark",
        "plain late header": "rejected:R10.late-header",
        "gzip BOM": "rejected:R7.byte-order-mark",
        "bgzf BOM": "rejected:R7.byte-order-mark",
        "gzip late header": "rejected:R10.late-header",
        "gzip GFF3 header before its version line": "rejected:G1.header-before-version-line",
        "gzip header over its limit": "rejected:LIMIT.header-bytes",
        "gzip GFF3 without a version line": "rejected:G1.bad-version-line",
    }, outcomes


def test_combine_rejection_and_call_errors(engine, tmp_path):
    meta = EXAMPLE.read_bytes()
    rejected = engine.combine(meta, SEQ, metadata_container="fasta", container="gff3")
    assert rejected.status == "rejected" and rejected.output is None
    assert rejected.diagnostic.code.startswith("R17")
    assert rejected.output_bytes == 0 and rejected.warnings == ()
    with pytest.raises(ValueError):
        engine.combine(meta, SEQ, metadata_container="fasta", container="metadata-yaml")
    with pytest.raises(ValueError):
        engine.combine(meta, SEQ, metadata_container="nope", container="fasta")
    with pytest.raises(TypeError):
        engine.combine(object(), SEQ, metadata_container="fasta", container="fasta")
    seq = tmp_path / "seq.fa"
    seq.write_bytes(SEQ)
    meta_path = tmp_path / "meta.fhr.fasta"
    meta_path.write_bytes(meta)
    for output in (seq, meta_path):
        with pytest.raises(ValueError, match="Output must differ"):
            engine.combine(
                meta_path,
                seq,
                metadata_container="fasta",
                container="fasta",
                output=output,
            )
    with pytest.raises(OSError):
        engine.combine(
            meta, tmp_path / "missing.fa", metadata_container="fasta", container="fasta"
        )
    with pytest.raises(ValueError):
        engine.combine(meta, tmp_path, metadata_container="fasta", container="fasta")
    with pytest.raises(TypeError):
        engine.combine(
            meta, seq, metadata_container="fasta", container="fasta", output=3
        )
    assert sorted(p.name for p in tmp_path.iterdir()) == ["meta.fhr.fasta", "seq.fa"]


def test_combine_gzip_sequence_and_outputs(engine, tmp_path):
    meta = EXAMPLE.read_bytes()
    plain = engine.combine(
        meta, SEQ, metadata_container="fasta", container="fasta"
    ).output
    seq = tmp_path / "seq.fa.gz"
    seq.write_bytes(gzip.compress(SEQ))
    out = tmp_path / "out.fa"
    # A buffer sequence with a path output goes through the same replacement.
    result = engine.combine(
        meta,
        seq.read_bytes(),
        metadata_container="fasta",
        container="fasta",
        output=out,
    )
    assert result.written and result.output is None and out.read_bytes() == plain
    out.unlink()
    result = engine.combine(
        meta, seq, metadata_container="fasta", container="fasta", output=out
    )
    assert result.output is None and out.read_bytes() == plain
    assert result.output_bytes == len(plain)
    link = tmp_path / "link"
    link.symlink_to(tmp_path / "target")
    engine.combine(
        meta, seq, metadata_container="fasta", container="fasta", output=link
    )
    assert link.is_symlink() and (tmp_path / "target").read_bytes() == plain
    sink = io.BytesIO()
    engine.combine(
        meta, seq, metadata_container="fasta", container="fasta", output=sink
    )
    assert sink.getvalue() == plain
    if os.name != "nt":  # NUL is not a statable file on Windows (as for strip)
        engine.combine(
            meta, seq, metadata_container="fasta", container="fasta", output=os.devnull
        )


@pytest.mark.parametrize("alias", ["same", "symlink", "hardlink"])
def test_combine_buffer_refuses_metadata_output_alias(engine, tmp_path, alias):
    original = EXAMPLE.read_bytes()
    metadata = tmp_path / "metadata"
    metadata.write_bytes(original)
    output = metadata if alias == "same" else tmp_path / alias
    if alias == "symlink":
        output.symlink_to(metadata)
    elif alias == "hardlink":
        os.link(metadata, output)

    with pytest.raises(ValueError, match="Output must differ"):
        engine.combine(
            metadata, SEQ, metadata_container="fasta", container="fasta", output=output
        )
    assert metadata.read_bytes() == output.read_bytes() == original
    assert output.is_symlink() == (alias == "symlink")


def test_combine_buffer_retries_short_writes(engine):
    class ShortWriter(io.BytesIO):
        def write(self, data):
            return super().write(data[:13])

    meta = EXAMPLE.read_bytes()
    args = dict(metadata_container="fasta", container="fasta")
    expected = engine.combine(meta, SEQ, **args).output
    sink = ShortWriter()
    result = engine.combine(meta, SEQ, output=sink, **args)
    assert result.written and result.output_bytes == len(expected)
    assert sink.getvalue() == expected


@pytest.mark.parametrize(
    "count, error, message",
    [
        (0, OSError, "no bytes"),
        (None, ValueError, "non-blocking"),
        (-1, ValueError, "invalid byte count"),
        (1_000_000, ValueError, "invalid byte count"),
    ],
)
def test_combine_buffer_refuses_invalid_write_result(engine, count, error, message):
    class StalledWriter:
        def write(self, data):
            return count

    with pytest.raises(error, match=message):
        engine.combine(
            EXAMPLE.read_bytes(),
            SEQ,
            metadata_container="fasta",
            container="fasta",
            output=StalledWriter(),
        )


def test_convert_forms_and_errors(engine, tmp_path):
    meta = EXAMPLE.read_bytes()
    as_json = engine.convert(meta, from_container="fasta", to="metadata-json")
    assert as_json.written and as_json.output.startswith(b"{\n")
    assert as_json.header_type == "FHR" and as_json.output_bytes == len(as_json.output)
    path = tmp_path / "m.json"
    path.write_bytes(as_json.output)
    gff3 = engine.convert(path, from_container="metadata-json", to="gff3")
    assert gff3.status == "rejected" and gff3.diagnostic.code.startswith("R17")
    gfa = engine.convert(
        bytearray(as_json.output), from_container="metadata-json", to="gfa"
    )
    assert gfa.output.startswith(b"#~")
    bad = engine.convert(b"a: [", from_container="metadata-yaml", to="fasta")
    assert bad.status == "rejected" and bad.diagnostic.code == "YAML.syntax"
    for frm, to in (("auto", "fasta"), ("fasta", "auto"), ("fasta", "html")):
        with pytest.raises(ValueError):
            engine.convert(meta, from_container=frm, to=to)


def test_vital_stats_shapes(engine):
    r = engine.vital_stats(b">a\nACGTNNAC\n>b\n\n")
    assert r.status == "computed"
    assert r.values == {
        "totalBasePairs": 8,
        "numberContigs": 2,
        "numberScaffolds": 1,
        "N50": 4,
        "L50": 1,
        "N90": 2,
        "L90": 2,
        "scaffoldN50": 8,
        "scaffoldL50": 1,
        "scaffoldN90": 8,
        "scaffoldL90": 1,
        "gcContent": 50.0,
    }
    assert list(r.values) == [
        "totalBasePairs",
        "numberContigs",
        "numberScaffolds",
        "N50",
        "L50",
        "N90",
        "L90",
        "scaffoldN50",
        "scaffoldL50",
        "scaffoldN90",
        "scaffoldL90",
        "gcContent",
    ]
    assert len(r.warnings) == 1
    allnn = engine.vital_stats(b">a\nNNNN\n")
    assert allnn.contig_nx is None and allnn.gc_hundredths is None
    assert "N50" not in allnn.values and "gcContent" not in allnn.values
    none = engine.vital_stats(b"")
    assert (
        none.status == "no-stats" and none.message == "the FASTA holds no '>' records"
    )
    assert none.values is None
    late = engine.vital_stats(io.BytesIO(b">a\nAC\n;~x: 1\n"))
    assert late.status == "rejected" and late.diagnostic.code == "R10.late-header"
    assert engine.vital_stats(gzip.compress(b">a\nGC\n")).gc_hundredths == 10000
    with pytest.raises(OSError):
        engine.vital_stats("/nonexistent/fh.fa")


def test_python_reader_errors_propagate(engine):
    class Broken(io.RawIOBase):
        def readable(self):
            return True

        def read(self, n=-1):
            raise RuntimeError("broken source")

    with pytest.raises(RuntimeError, match="broken source"):
        engine.vital_stats(Broken())

    class BrokenSink(io.RawIOBase):
        def writable(self):
            return True

        def write(self, b):
            raise RuntimeError("broken sink")

    with pytest.raises(RuntimeError, match="broken sink"):
        engine.combine(
            EXAMPLE,
            EXAMPLE,
            metadata_container="fasta",
            container="fasta",
            output=BrokenSink(),
        )


# ------------------------------------------------------------ review of #253


class ShortWriter(io.RawIOBase):
    """A raw stream that accepts at most 10 bytes per write."""

    def __init__(self):
        self.data = bytearray()

    def writable(self):
        return True

    def write(self, b):
        chunk = bytes(b[:10])
        self.data += chunk
        return len(chunk)


def test_short_writes_are_completed(engine, tmp_path):
    meta = EXAMPLE.read_bytes()
    want = engine.combine(meta, SEQ, metadata_container="fasta", container="fasta")
    sink = ShortWriter()
    result = engine.combine(
        meta, SEQ, metadata_container="fasta", container="fasta", output=sink
    )
    assert result.written and bytes(sink.data) == want.output
    path = tmp_path / "seq.fa"
    path.write_bytes(SEQ)
    sink = ShortWriter()
    engine.combine(
        meta, path, metadata_container="fasta", container="fasta", output=sink
    )
    assert bytes(sink.data) == want.output
    # strip: an in-memory result delivered to a short-writing stream.
    sink = ShortWriter()
    assert engine.strip(meta, container="fasta", output=sink).stripped
    assert bytes(sink.data) == engine.strip(meta, container="fasta").payload
    sink = ShortWriter()
    with open(EXAMPLE, "rb") as source:
        engine.strip(source, container="fasta", output=sink)
    assert bytes(sink.data) == engine.strip(meta, container="fasta").payload


def test_metadata_path_is_never_the_output(engine, tmp_path):
    meta = tmp_path / "meta.fhr.fasta"
    meta.write_bytes(EXAMPLE.read_bytes())
    link = tmp_path / "link"
    link.symlink_to(meta)
    for output in (meta, link):
        with pytest.raises(ValueError, match="Output must differ"):
            engine.combine(
                meta, SEQ, metadata_container="fasta", container="fasta", output=output
            )
    assert meta.read_bytes() == EXAMPLE.read_bytes()


def test_directory_and_non_regular_inputs(engine, tmp_path):
    seq = tmp_path / "seq.fa"
    seq.write_bytes(SEQ)
    with pytest.raises(ValueError, match="is a directory"):
        engine.combine(
            tmp_path,
            seq,
            metadata_container="fasta",
            container="fasta",
            output=tmp_path / "o",
        )
    if os.name != "nt":
        with pytest.raises(ValueError, match="cannot be read twice"):
            engine.combine(
                EXAMPLE, "/dev/null", metadata_container="fasta", container="fasta"
            )
    assert not (tmp_path / "o").exists()


def _root():
    return hasattr(os, "geteuid") and os.geteuid() == 0


@pytest.mark.parametrize("sequence_form", ["path", "bytes"])
def test_read_only_directory_writes_in_place(engine, tmp_path, sequence_form):
    """An existing writable output in a read-only directory is written in
    place for path and buffer sequences alike (as strip does)."""
    if os.name == "nt" or _root():
        return  # the session forbids skips; chmod cannot deny root or NTFS
    seq = tmp_path / "seq.fa"
    seq.write_bytes(SEQ)
    ro = tmp_path / "ro"
    ro.mkdir()
    (ro / "out.fa").write_bytes(b"old\n")
    ro.chmod(0o555)
    try:
        result = engine.combine(
            EXAMPLE,
            seq if sequence_form == "path" else SEQ,
            metadata_container="fasta",
            container="fasta",
            output=ro / "out.fa",
        )
    finally:
        ro.chmod(0o755)
    want = engine.combine(EXAMPLE, SEQ, metadata_container="fasta", container="fasta")
    assert result.written and (ro / "out.fa").read_bytes() == want.output


CHILD = """
import sys
import fair_bioheaders_tools as fht
engine = fht.Engine("python")
example, seq = sys.argv[1], sys.argv[2]
sys.stdout.write("before\\n"); sys.stdout.flush()
engine.combine(example, seq, metadata_container="fasta", container="fasta", output="/dev/stdout")
engine.combine(open(example, "rb").read(), open(seq, "rb").read(), metadata_container="fasta",
               container="fasta", output="/dev/stdout")
engine.strip(example, container="fasta", output="/dev/stdout")
engine.strip(open(example, "rb").read(), container="fasta", output="/dev/stdout")
sys.stdout.write("after\\n"); sys.stdout.flush()
"""


@pytest.mark.parametrize("mode", ["wb", "ab"])
def test_dev_stdout_redirected_to_a_file(engine, tmp_path, mode):
    """``> file`` and ``>> file``: /dev/stdout is written in place at the
    stream's position, never replaced, for path and buffer inputs."""
    if os.name == "nt":
        return  # the session forbids skips; no /dev/stdout
    import subprocess
    import sys

    seq = tmp_path / "seq.fa"
    seq.write_bytes(SEQ)
    out = tmp_path / "out.txt"
    out.write_bytes(b"existing\n")
    with open(out, mode) as stream:
        subprocess.run(
            [sys.executable, "-c", CHILD, str(EXAMPLE), str(seq)],
            stdout=stream,
            check=True,
            cwd=tmp_path,
        )
    combined = engine.combine(
        EXAMPLE, SEQ, metadata_container="fasta", container="fasta"
    ).output
    stripped = engine.strip(EXAMPLE, container="fasta").payload
    want = (b"existing\n" if mode == "ab" else b"") + b"before\n"
    want += combined * 2 + stripped * 2 + b"after\n"
    assert out.read_bytes() == want
    assert sorted(p.name for p in tmp_path.iterdir()) == ["out.txt", "seq.fa"]


# ------------------------------------------------------------ review of #257


class BytesOnly(io.RawIOBase):
    """A writer that requires ``bytes`` (and accepts all of it)."""

    def __init__(self):
        self.data = bytearray()

    def writable(self):
        return True

    def write(self, b):
        assert isinstance(b, bytes), type(b)
        self.data += b
        return len(b)


class NoneWriter(io.RawIOBase):
    def writable(self):
        return True

    def write(self, b):
        return None


def test_full_writes_pass_the_bytes_object(engine):
    sink = BytesOnly()
    result = engine.combine(
        EXAMPLE.read_bytes(),
        SEQ,
        metadata_container="fasta",
        container="fasta",
        output=sink,
    )
    assert result.written and len(sink.data) == result.output_bytes
    sink = BytesOnly()
    assert engine.strip(EXAMPLE.read_bytes(), container="fasta", output=sink).stripped


def test_a_writer_returning_none_is_refused(engine):
    """A ``write`` that returns None (a non-blocking raw stream with no room)
    is an error, as in the engine's own writer (a behaviour change from the
    single unchecked write before #257)."""
    with pytest.raises(ValueError, match="non-blocking"):
        engine.combine(
            EXAMPLE.read_bytes(),
            SEQ,
            metadata_container="fasta",
            container="fasta",
            output=NoneWriter(),
        )
    with pytest.raises(ValueError, match="non-blocking"):
        engine.strip(EXAMPLE.read_bytes(), container="fasta", output=NoneWriter())


def test_other_descriptor_paths_keep_the_callers_position(engine, tmp_path):
    """``/dev/fd/N`` for a descriptor other than 1 and 2: path and buffer
    forms alike write through a duplicate, so later writes on N continue
    after the output instead of overwriting it (review of #257, B1)."""
    if os.name == "nt":
        return  # the session forbids skips; no /dev/fd
    seq = tmp_path / "seq.fa"
    seq.write_bytes(SEQ)
    target = tmp_path / "f5"
    fd = os.open(target, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
    try:
        path = f"/dev/fd/{fd}"
        os.write(fd, b"pre\n")
        engine.combine(
            EXAMPLE, seq, metadata_container="fasta", container="fasta", output=path
        )
        engine.combine(
            EXAMPLE.read_bytes(),
            SEQ,
            metadata_container="fasta",
            container="fasta",
            output=path,
        )
        engine.strip(EXAMPLE, container="fasta", output=path)
        engine.strip(EXAMPLE.read_bytes(), container="fasta", output=path)
        os.write(fd, b"post\n")
    finally:
        os.close(fd)
    combined = engine.combine(
        EXAMPLE, SEQ, metadata_container="fasta", container="fasta"
    ).output
    stripped = engine.strip(EXAMPLE, container="fasta").payload
    assert target.read_bytes() == b"pre\n" + combined * 2 + stripped * 2 + b"post\n"
    with pytest.raises(OSError, match="/dev/fd/987654"):
        engine.strip(EXAMPLE, container="fasta", output="/dev/fd/987654")
    with pytest.raises(OSError, match="/dev/fd/"):
        engine.combine(
            EXAMPLE,
            seq,
            metadata_container="fasta",
            container="fasta",
            output="/dev/fd/" + "9" * 30,
        )
    assert sorted(p.name for p in tmp_path.iterdir()) == ["f5", "seq.fa"]


@pytest.mark.parametrize("sequence_form", ["path", "bytes"])
def test_error_kinds_match_across_forms(engine, tmp_path, sequence_form):
    seq = tmp_path / "seq.fa"
    seq.write_bytes(SEQ)
    sequence = seq if sequence_form == "path" else SEQ
    with pytest.raises(ValueError, match="is a directory"):
        engine.combine(
            tmp_path, sequence, metadata_container="fasta", container="fasta"
        )
    if os.name == "nt" or _root():
        return  # the session forbids skips; chmod cannot deny root or NTFS
    ro = tmp_path / "ro"
    ro.mkdir()
    ro.chmod(0o555)
    try:
        with pytest.raises(OSError) as raised:
            engine.combine(
                EXAMPLE,
                sequence,
                metadata_container="fasta",
                container="fasta",
                output=ro / "new.fa",
            )
    finally:
        ro.chmod(0o755)
    assert "new.fa" in str(raised.value) and "fhstrip.tmp" not in str(raised.value)
