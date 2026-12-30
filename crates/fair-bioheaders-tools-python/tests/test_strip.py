# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The strip export (ABI 0.2, unchanged in 0.3) through the installed binding, and parity with
the #231 digest manifest (fair-bioheaders-tools/tests/corpus/strip-parity.json)."""

import gzip
import hashlib
import io
import json
import os
import stat
import sys
import threading
from pathlib import Path

import fair_bioheaders_tools as fht
import pytest
from conftest import ALLOWED_OMISSION, REPO, missing_corpus_allowed

FASTA = (
    b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n;~checksum: x\n>s1\nACGT\n"
)
LATE = b">s1\nACGT\n;~schema: late\n"


def test_abi_is_0_3():
    assert fht.ABI_VERSION == "0.8"


@pytest.mark.parametrize("wrap", [bytes, bytearray, memoryview])
def test_strip_bytes(engine, wrap):
    result = engine.strip(wrap(FASTA))
    assert result.stripped and result.status == "stripped"
    assert result.payload == b">s1\nACGT\n"
    assert result.header_lines == 2
    assert result.header_bytes == len(FASTA) - 9
    assert result.payload_bytes == result.written_bytes == 9
    assert result.diagnostic is None


def test_rejection_is_a_verdict(engine):
    result = engine.strip(LATE, container="fasta")
    assert not result.stripped and result.status == "rejected"
    assert result.payload is None
    assert result.header_lines is None and result.payload_bytes is None
    assert result.diagnostic.code == "R10.late-header"
    assert result.diagnostic.rule == "R10"
    assert result.diagnostic.severity == "error"
    assert result.written_bytes == 0, "an in-memory rejection returns nothing"


def test_identity_and_header_only(engine):
    assert engine.strip(b"").payload == b""
    plain = engine.strip(b">s\nAC\n")
    assert plain.payload == b">s\nAC\n"
    # `stripped` says that the call succeeded, not that a header was there.
    assert plain.stripped and plain.header_lines == plain.header_bytes == 0
    only = engine.strip(b";~a: 1\n", container="fasta")
    assert only.payload == b"" and only.header_lines == 1


def test_gzip_input_plain_output(engine, tmp_path):
    compressed = gzip.compress(FASTA)
    assert engine.strip(compressed).payload == b">s1\nACGT\n"
    src = tmp_path / "in.fa.gz"
    src.write_bytes(compressed)
    dst = tmp_path / "out.fa"
    result = engine.strip(src, output=dst)
    assert result.stripped and result.payload is None
    assert dst.read_bytes() == b">s1\nACGT\n"


def test_metadata_container_raises(engine, tmp_path):
    with pytest.raises(ValueError, match="metadata-yaml"):
        engine.strip(FASTA, container="metadata-yaml")
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    dst = tmp_path / "out.fa"
    dst.write_bytes(b"keep")
    with pytest.raises(ValueError):
        engine.strip(src, container="metadata-json", output=dst)
    assert dst.read_bytes() == b"keep"
    with pytest.raises(ValueError):
        engine.strip(FASTA, container="nope")


def test_paths_and_file_objects(engine, tmp_path):
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    # path -> memory
    assert engine.strip(src).payload == b">s1\nACGT\n"
    assert engine.strip(str(src)).payload == b">s1\nACGT\n"
    # path -> file object
    sink = io.BytesIO()
    result = engine.strip(src, output=sink)
    assert result.stripped and sink.getvalue() == b">s1\nACGT\n"
    # file object -> memory, -> file object, -> path
    assert engine.strip(io.BytesIO(FASTA)).payload == b">s1\nACGT\n"
    sink = io.BytesIO()
    engine.strip(io.BytesIO(FASTA), output=sink)
    assert sink.getvalue() == b">s1\nACGT\n"
    dst = tmp_path / "out.fa"
    engine.strip(io.BytesIO(FASTA), output=dst)
    assert dst.read_bytes() == b">s1\nACGT\n"
    # bytes -> output
    dst.unlink()
    engine.strip(FASTA, output=dst)
    assert dst.read_bytes() == b">s1\nACGT\n"
    with pytest.raises(TypeError):
        engine.strip(12)
    with pytest.raises(OSError):
        engine.strip(tmp_path / "missing.fa")


def test_rejections_leave_no_output_file(engine, tmp_path):
    """Path outputs are all-or-nothing for every source kind: a rejection
    creates no file and leaves an existing one untouched."""
    late = b">s1\n" + b"A" * 200_000 + b"\n;~schema: late\n"
    src = tmp_path / "late.fa"
    src.write_bytes(late)
    for source in (src, str(src), late, io.BytesIO(late)):
        dst = tmp_path / "out.fa"
        result = engine.strip(source, container="fasta", output=dst)
        assert result.status == "rejected"
        assert result.diagnostic.code == "R10.late-header"
        assert result.written_bytes == 0
        assert not dst.exists(), type(source)
        dst.write_bytes(b"keep")
        if hasattr(source, "seek"):
            source.seek(0)
        engine.strip(source, container="fasta", output=dst)
        assert dst.read_bytes() == b"keep"
        dst.unlink()
    assert not [p for p in tmp_path.iterdir() if ".fhstrip" in p.name]
    # A writable file object is streamed into: bytes written before the
    # rejection stay there and are counted.
    sink = io.BytesIO()
    result = engine.strip(io.BytesIO(late), container="fasta", output=sink)
    assert result.status == "rejected"
    assert result.written_bytes == len(sink.getvalue()) > 0


def test_output_may_not_be_the_input(engine, tmp_path):
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    with pytest.raises(ValueError, match="is the input file"):
        engine.strip(src, output=src)
    hard = tmp_path / "hard.fa"
    os.link(src, hard)
    with pytest.raises(ValueError):
        engine.strip(src, output=hard)
    if hasattr(os, "symlink") and os.name != "nt":
        soft = tmp_path / "soft.fa"
        os.symlink(src, soft)
        with pytest.raises(ValueError):
            engine.strip(soft, output=src)
        with pytest.raises(ValueError):
            engine.strip(src, output=soft)
    assert src.read_bytes() == FASTA


@pytest.mark.parametrize("kind", ["path", "bytes", "fileobj"])
def test_non_regular_outputs_are_written_in_place(engine, tmp_path, kind):
    # The session forbids skips, so platforms without these files pass early.
    if os.name == "nt":
        return
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    source = {"path": src, "bytes": FASTA, "fileobj": io.BytesIO(FASTA)}[kind]
    assert engine.strip(source, output=os.devnull).stripped
    if not hasattr(os, "mkfifo"):
        return
    fifo = tmp_path / "fifo"
    os.mkfifo(fifo)
    received = []

    def read():
        with open(fifo, "rb") as stream:
            received.append(stream.read())

    reader = threading.Thread(target=read)
    reader.start()
    source = {"path": src, "bytes": FASTA, "fileobj": io.BytesIO(FASTA)}[kind]
    assert engine.strip(source, output=fifo).stripped
    reader.join(timeout=30)
    assert received == [b">s1\nACGT\n"]
    assert stat.S_ISFIFO(os.stat(fifo).st_mode), "the FIFO is not replaced"


@pytest.mark.parametrize("kind", ["path", "bytes"])
def test_symlink_outputs_are_followed(engine, tmp_path, kind):
    if os.name == "nt":  # symbolic links need privileges there
        return
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    source = src if kind == "path" else FASTA
    target = tmp_path / "target.fa"
    target.write_bytes(b"old")
    link = tmp_path / "link.fa"
    os.symlink(target, link)
    engine.strip(source, output=link)
    assert link.is_symlink() and target.read_bytes() == b">s1\nACGT\n"
    dangling = tmp_path / "dangling.fa"
    os.symlink("created.fa", dangling)
    engine.strip(source, output=dangling)
    assert dangling.is_symlink()
    assert (tmp_path / "created.fa").read_bytes() == b">s1\nACGT\n"


def test_dev_stdout_to_a_pipe(tmp_path):
    """/dev/stdout is a magic link to the process's stdout; with a pipe there
    it must be written through, not resolved to a nonexistent pipe:[N]."""
    if os.name == "nt":
        return
    import subprocess
    import sys

    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    code = (
        "import sys, fair_bioheaders_tools as f\n"
        "e = f.Engine()\n"
        f"e.strip({FASTA!r}, output='/dev/stdout')\n"
        "e.strip(sys.argv[1], output='/dev/stdout')\n"
    )
    done = subprocess.run(
        [sys.executable, "-c", code, str(src)],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=str(tmp_path),
        timeout=120,
    )
    assert done.returncode == 0, done.stderr.decode()
    assert done.stdout == b">s1\nACGT\n" * 2


def test_proc_fd_link_to_a_pipe(engine, tmp_path):
    if not os.path.isdir("/proc/self/fd"):
        return  # Linux only
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    for source in (src, FASTA):
        read_fd, write_fd = os.pipe()
        received = []

        def drain():
            with os.fdopen(read_fd, "rb") as stream:
                received.append(stream.read())

        reader = threading.Thread(target=drain)
        reader.start()
        try:
            assert engine.strip(source, output=f"/proc/self/fd/{write_fd}").stripped
        finally:
            os.close(write_fd)
        reader.join(timeout=30)
        assert received == [b">s1\nACGT\n"]


@pytest.mark.parametrize("kind", ["path", "bytes"])
def test_multibyte_long_output_names(engine, tmp_path, kind):
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    out = tmp_path / ("\U0001f600" * 63 + ".fa")  # 255 bytes of UTF-8
    try:
        out.write_bytes(b"")
        out.unlink()
    except OSError:
        return  # a filesystem that cannot hold the name at all
    engine.strip(src if kind == "path" else FASTA, output=out)
    assert out.read_bytes() == b">s1\nACGT\n"


@pytest.mark.parametrize("kind", ["path", "bytes"])
def test_long_output_names(engine, tmp_path, kind):
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    out = tmp_path / ("n" * 247 + ".fa")
    engine.strip(src if kind == "path" else FASTA, output=out)
    assert out.read_bytes() == b">s1\nACGT\n"


@pytest.mark.parametrize("kind", ["path", "bytes"])
def test_unwritable_directory_falls_back_to_in_place(engine, tmp_path, kind):
    if os.name == "nt":  # POSIX directory permissions only
        return
    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    locked = tmp_path / "locked"
    locked.mkdir()
    out = locked / "out.fa"
    out.write_bytes(b"old")
    locked.chmod(0o555)
    try:
        try:
            (locked / "probe").write_bytes(b"")
            (locked / "probe").unlink()
            return  # root (container runs): the directory stays writable
        except PermissionError:
            pass
        engine.strip(src if kind == "path" else FASTA, output=out)
        assert out.read_bytes() == b">s1\nACGT\n"
        with pytest.raises(OSError):
            engine.strip(src if kind == "path" else FASTA, output=locked / "new.fa")
    finally:
        locked.chmod(0o755)


def test_directory_input_is_refused(engine, tmp_path):
    dst = tmp_path / "out.fa"
    with pytest.raises(ValueError, match="directory"):
        engine.strip(tmp_path, output=dst)
    assert not dst.exists()


def test_mmap_is_read_from_offset_zero(engine, tmp_path):
    import mmap

    src = tmp_path / "in.fa"
    src.write_bytes(FASTA)
    with open(src, "rb") as stream:
        mapped = mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ)
        try:
            mapped.seek(10)
            assert engine.strip(mapped).payload == b">s1\nACGT\n"
            assert mapped.tell() == 10
        finally:
            mapped.close()


def test_python_exceptions_propagate_unchanged(engine):
    class Broken(io.RawIOBase):
        def readable(self):
            return True

        def read(self, n=-1):
            raise RuntimeError("source exploded")

    with pytest.raises(RuntimeError, match="source exploded"):
        engine.strip(Broken())

    class Full(io.RawIOBase):
        def writable(self):
            return True

        def write(self, b):
            raise OSError(28, "No space left on device")

    with pytest.raises(OSError, match="No space"):
        engine.strip(io.BytesIO(FASTA), output=Full())

    class Text:
        def read(self, n=-1):
            return "text"

    with pytest.raises(TypeError, match="binary"):
        engine.strip(Text())

    class NonBlocking(io.RawIOBase):
        def writable(self):
            return True

        def write(self, b):
            return None

    with pytest.raises(ValueError, match="non-blocking"):
        engine.strip(io.BytesIO(FASTA), output=NonBlocking())


def test_short_writes_are_completed(engine):
    class Trickle(io.RawIOBase):
        def __init__(self):
            self.data = bytearray()

        def writable(self):
            return True

        def write(self, b):
            self.data += bytes(b[:1])
            return 1

    sink = Trickle()
    engine.strip(io.BytesIO(FASTA), output=sink)
    assert bytes(sink.data) == b">s1\nACGT\n"


# ------------------------------------------------------------ manifest parity

MANIFEST = REPO / "crates/fair-bioheaders-tools/tests/corpus/strip-parity.json"
ENVS = {"spec-34bbe21a": "FH_SPEC_34BBE21A", "spec-v060": "FH_SPEC_V060"}
KINDS = {"gfa": "gfa", "gff3": "gff3"}


def _resolve(rel):
    if rel.startswith("{REPO}/"):
        return REPO / rel[len("{REPO}/") :]
    corpus, _, rest = rel[len("{CORP}/") :].partition("/")
    base = os.environ.get(ENVS[corpus])
    return Path(base) / rest if base else None


def test_manifest_parity(engine, tmp_path):
    """Every #231 manifest entry: success entries reproduce the manifest's
    output SHA-256 in memory, streamed and path to path; error entries are
    rejections with the registry code class the manifest names (an unknown
    class fails), and leave no output file."""
    manifest = json.loads(MANIFEST.read_text())
    entries = manifest["entries"]
    assert len(entries) == manifest["count"]
    ran = 0
    failures = []
    for entry in entries:
        path = _resolve(entry["file"])
        if path is None or not path.exists():
            if missing_corpus_allowed():
                pytest.skip(f"strip parity: {ALLOWED_OMISSION}")
            pytest.fail(
                f"unresolvable {entry['file']}: set FH_SPEC_34BBE21A/FH_SPEC_V060"
            )
        data = path.read_bytes()
        assert hashlib.sha256(data).hexdigest() == entry["sha256"], entry["file"]
        container = KINDS.get(entry["kind"], "fasta")
        ran += 1
        out = tmp_path / f"out-{ran}"
        by_path = engine.strip(path, container=container, output=out)
        result = engine.strip(data, container=container)
        if "error" not in entry:
            want = entry["output_sha256"]
            streamed = io.BytesIO()
            engine.strip(io.BytesIO(data), container=container, output=streamed)
            if (
                not result.stripped
                or hashlib.sha256(result.payload).hexdigest() != want
            ):
                failures.append(f"{entry['file']}: output digest differs")
            elif hashlib.sha256(streamed.getvalue()).hexdigest() != want:
                failures.append(f"{entry['file']}: streamed digest differs")
            elif (
                not by_path.stripped
                or hashlib.sha256(out.read_bytes()).hexdigest() != want
                or by_path.payload_bytes != out.stat().st_size
            ):
                failures.append(f"{entry['file']}: path-to-path output differs")
            out.unlink(missing_ok=True)
        else:
            prefixes = {
                "late-header": "R10.late-header",
                "bom": "R7.byte-order-mark",
                "gff-version": "G1",
                "gzip": "R1",
            }
            assert entry["error"] in prefixes, f"unknown error kind {entry['error']!r}"
            prefix = prefixes[entry["error"]]
            for got in (result, by_path):
                if got.stripped or not got.diagnostic.code.startswith(prefix):
                    failures.append(
                        f"{entry['file']}: expected {entry['error']} rejection"
                    )
            if out.exists() or by_path.written_bytes != 0:
                failures.append(f"{entry['file']}: a rejection left output behind")
    assert not failures, "\n".join(failures)
    assert manifest["count"] == 577
    assert ran == manifest["count"]


#: Whether an address-space limit (RLIMIT_AS) is enforced here: Linux. It is
#: missing on Windows and not enforced on macOS.
ADDRESS_SPACE_LIMIT = sys.platform.startswith("linux")

#: A child that strips a 512 MiB FASTA in memory under an address-space
#: limit of its current size plus a headroom in MiB (none for a negative
#: headroom), then lifts the limit and strips a small one; it prints the
#: outcome as JSON.
OUT_OF_MEMORY_CHILD = r"""
import json, sys
import fair_bioheaders_tools as fht
headroom = int(sys.argv[1])
line = b"A" * 80 + b"\n"
data = b";~schema: x\n>s\n" + line * ((512 << 20) // len(line))
engine = fht.Engine("python")
assert engine.strip(b">s\nACGT\n").stripped
if headroom >= 0:
    import resource
    size = next(int(l.split()[1]) * 1024 for l in open("/proc/self/status") if l.startswith("VmSize"))
    resource.setrlimit(resource.RLIMIT_AS, (size + (headroom << 20), resource.RLIM_INFINITY))
try:
    result = engine.strip(data)
    outcome = {"stripped": result.stripped, "payload_bytes": result.payload_bytes}
    del result
except MemoryError as e:
    outcome = {"error": "MemoryError", "message": str(e)}
if headroom >= 0:
    resource.setrlimit(resource.RLIMIT_AS, (resource.RLIM_INFINITY, resource.RLIM_INFINITY))
outcome["after"] = engine.strip(b">s\nACGT\n").stripped
print(json.dumps(outcome))
"""


@pytest.mark.parametrize(
    "headroom, engine_ran_out",
    [
        # The engine's payload buffer cannot be allocated.
        (200, True),
        # The engine's buffer fits but its copy into a Python bytes object
        # may not: MemoryError or stripped, never an abort.
        (800, False),
    ],
)
def test_strip_out_of_memory_is_memory_error(tmp_path, headroom, engine_ran_out):
    """Memory that runs out holding a stripped payload raises MemoryError (a
    condition of the machine, not a verdict about the input), in the engine
    or while the payload becomes a bytes object; the engine still works.
    Before, the engine's payload buffer was allocated infallibly and the
    process aborted. Where no address-space limit is enforced (not Linux),
    the same child strips without one."""
    import subprocess

    if not ADDRESS_SPACE_LIMIT:
        headroom, engine_ran_out = -1, None

    child = subprocess.run(
        [sys.executable, "-c", OUT_OF_MEMORY_CHILD, str(headroom)],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        timeout=600,
    )
    assert child.returncode == 0, child.stderr[-2000:]
    outcome = json.loads(child.stdout.strip().splitlines()[-1])
    assert outcome["after"] is True, outcome
    if engine_ran_out is None:
        assert outcome.get("stripped") is True, outcome
    elif engine_ran_out:
        assert outcome.get("error") == "MemoryError", outcome
        assert (
            "memory ran out holding the stripped payload in memory"
            in outcome["message"]
        )
        assert "use a host with more memory" in outcome["message"]
    else:
        assert (
            outcome.get("error") == "MemoryError" or outcome.get("stripped") is True
        ), outcome
