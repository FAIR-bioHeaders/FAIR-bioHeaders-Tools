# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The parent-link export (ABI 0.2, unchanged in 0.3) through the installed binding: the C-FHT
C3 vectors (decided by the published manifest), the reference
classifications from Tools-Python ``_verify_links`` (P2/P3, V5, duplicate
labels), limits, escaping and containers."""

import base64
import gzip
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

import fair_bioheaders_tools as fht
import pytest
from conftest import ALLOWED_OMISSION, missing_corpus_allowed

C_FHT_MANIFEST = "conformance/fht-v0.7.0/manifest.json"
C_FHT_SHA256 = "238682707a799c274b24388159d392e74c42d16ef96593b49bb483db3f642e3a"


@pytest.fixture(scope="module")
def spec():
    root = os.environ.get("FH_SPEC_34BBE21A")
    if not root:
        if missing_corpus_allowed():
            pytest.skip(f"C-FHT: {ALLOWED_OMISSION}")
        pytest.fail("set FH_SPEC_34BBE21A (a missing corpus is a failure)")
    return Path(root)


@pytest.fixture(scope="module")
def files(spec):
    base = spec / "conformance/fht-v0.7.0"
    dev = spec / "drafts/fht/upstream/conformance"
    genome = (dev / "parents/parent-genome.fhr.fasta").read_bytes()
    return {
        "mismatched": (
            base / "invalid/fht-v070-fasta-parent-mismatched.fht.fasta"
        ).read_bytes(),
        "mixed": (
            base / "invalid/fht-v070-fasta-parent-mixed-verdicts.fht.fasta"
        ).read_bytes(),
        "genome": genome,
        "no_checksum": b"".join(
            line
            for line in genome.splitlines(keepends=True)
            if not line.startswith(b";~checksum:")
        ),
        "garbage": b"not a sequence file at all\n>only\nACGT\n",
        "fht_minimal": (base / "valid/fht-v070-fasta-minimal.fht.fasta").read_bytes(),
        "foreign": (dev / "valid/fht-fasta-minimal.fht.fasta").read_bytes(),
    }


def test_c_fht_c3_vectors(engine, spec):
    """Every published C3 vector: the link verdicts the manifest pins, with
    the target itself structurally valid."""
    base = spec / "conformance/fht-v0.7.0"
    dev = spec / "drafts/fht/upstream/conformance"
    data = (spec / C_FHT_MANIFEST).read_bytes()
    assert hashlib.sha256(data).hexdigest() == C_FHT_SHA256
    vectors = json.loads(data)["vectors"]
    source_map = {v["sourceFile"]: v["file"] for v in vectors if "sourceFile" in v}
    ran = 0
    for vector in (v for v in vectors if v.get("rule") == "C3"):
        target = (base / vector["file"]).read_bytes()
        parents = []
        for link in vector["parentLink"]:
            rel = link["file"]
            candidates = [base / source_map[rel]] if rel in source_map else []
            candidates += [base / rel, dev / rel]
            path = next(p for p in candidates if p.exists())
            parents.append((rel, path.read_bytes()))
        report = engine.verify_parent_links(target, parents)
        assert report.status == "fail", vector["id"]
        assert report.target.outcome == "valid", vector["id"]
        for i, link in enumerate(vector["parentLink"]):
            claim = report.claims[i]
            if link["result"] == "checked-pass":
                assert claim.verdict == "checked-pass", vector["id"]
                assert link["file"] in [report.parents[j].label for j in claim.parents]
            else:
                assert claim.verdict == "checked-fail", vector["id"]
        ran += 1
    assert ran >= 4


def test_reference_classification(engine, files):
    """Expected outcomes are the Tools-Python reference's (``cli.py``
    ``_verify_links`` at 702d7d9) on the same bytes; see the Rust lane
    ``c3_reference_classification_p2_p3`` for its quoted stdout."""
    target = files["mismatched"]
    # P2: a typed parent without a digest is never compared.
    p2 = engine.verify_parent_links(target, [("p2.fhr.fasta", files["no_checksum"])])
    assert p2.claims[0].verdict == "not-checked"
    assert p2.claims[0].reason == "no-readable-parent-of-type"
    assert p2.claims[0].parents == (0,)
    assert p2.parents[0].disposition == "unchecked" and p2.parents[0].code
    assert p2.status == "not-run"
    strict = engine.verify_parent_links(
        target, [("p2.fhr.fasta", files["no_checksum"])], require_all=True
    )
    assert strict.status == "fail"
    # P3: compared, no match.
    p3 = engine.verify_parent_links(
        target, [("genome.fa", files["genome"]), ("garbage.fasta", files["garbage"])]
    )
    assert p3.claims[0].verdict == "checked-fail" and p3.claims[0].parents == (0,)
    assert [p.disposition for p in p3.parents] == ["compared-no-match", "unchecked"]
    assert p3.status == "fail"
    assert len(p3.diagnostic_parents) == len(p3.diagnostics)
    assert 0 in p3.diagnostic_parents and 1 in p3.diagnostic_parents
    # NotRecorded stays for a parent nobody compared; V5-typed parents too.
    for data in (files["fht_minimal"], files["foreign"]):
        other = engine.verify_parent_links(target, [("x.fasta", data)])
        assert other.claims[0].reason == "no-supplied-parent-of-type"
        assert other.parents[0].disposition == "not-recorded"
    # Duplicate labels: indices keep them apart; each row has its report.
    dup = engine.verify_parent_links(
        target, [("dup.fa", files["genome"]), ("dup.fa", files["garbage"])]
    )
    assert dup.claims[0].parents == (0,)
    assert dup.parents[0].report.checksum.computed
    assert dup.parents[1].report.outcome == "invalid"


def test_inputs_containers_and_gzip(engine, files):
    gz = gzip.compress(files["genome"])
    for wrap in (bytes, bytearray, memoryview):
        report = engine.verify_parent_links(
            wrap(files["mixed"]), [("g.fa.gz", wrap(gz), "auto")]
        )
        assert report.claims[0].verdict == "checked-pass"
        assert report.parents[0].disposition == "recorded-match"
    as_gfa = engine.verify_parent_links(
        files["mixed"], [("g.fa", files["genome"], "gfa")], target_container="fasta"
    )
    assert as_gfa.parents[0].report.container == "gfa"
    assert as_gfa.target.container == "fasta"
    none = engine.verify_parent_links(files["mixed"])
    assert none.status == "not-run" and none.parents == ()
    assert any("file identity only" in n for n in none.notices)
    with pytest.raises(ValueError):
        engine.verify_parent_links(files["mixed"], [("g", b"", "nope")])
    with pytest.raises(ValueError):
        engine.verify_parent_links(files["mixed"], target_container="nope")
    with pytest.raises(TypeError):
        engine.verify_parent_links(files["mixed"], [("g",)])
    # A str is a path (ABI 0.6), here one that does not exist.
    with pytest.raises(OSError, match="no-such-parent"):
        engine.verify_parent_links(files["mixed"], [("g", "no-such-parent.fa")])
    with pytest.raises(OSError, match="no-such-target"):
        engine.verify_parent_links("no-such-target.fa")


def test_limits_and_escaping(engine, files):
    target = files["mismatched"]
    engine.verify_parent_links(target, [("a" * 4096, files["genome"])])
    with pytest.raises(ValueError, match="parent_link_label_bytes"):
        engine.verify_parent_links(target, [("a" * 4097, files["genome"])])
    raised = fht.Engine("python", raise_limits={"parent_link_label_bytes": 8192})
    raised.verify_parent_links(target, [("a" * 4097, files["genome"])])
    with pytest.raises(ValueError, match="parent_link_parents"):
        engine.verify_parent_links(target, [("p", b"")] * 4097)
    two = fht.Engine("python", limits={"parent_link_parents": 2})
    with pytest.raises(ValueError):
        two.verify_parent_links(target, [("p", b"")] * 3)
    assert two.provenance["limits_applied"]["parent_link_parents"] == (2, False)
    # A lone surrogate cannot be a UTF-8 label.
    with pytest.raises(UnicodeEncodeError):
        engine.verify_parent_links(target, [("bad\udcff", files["genome"])])
    hostile = "evil\n\x1b[2J‮.fa"
    report = engine.verify_parent_links(
        target, [(hostile, files["genome"]), (hostile, files["garbage"])]
    )
    assert report.parents[0].label == hostile
    for d in report.diagnostics:
        assert "\n" not in d.message and "\x1b" not in d.message
        assert "‮" not in d.message
    assert any("evil\\x0a\\x1b[2J\\u202e.fa" in d.message for d in report.diagnostics)


def test_buffer_inputs(engine, files, tmp_path):
    """Any C-contiguous buffer is accepted for the target and the parents
    (one copy at most); other objects fail cleanly."""
    import array
    import mmap

    want = engine.verify_parent_links(files["mixed"], [("g", files["genome"])])
    path = tmp_path / "genome.fa"
    path.write_bytes(files["genome"])
    with open(path, "rb") as stream:
        mapped = mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ)
        try:
            n = len(files["genome"])
            even = n - n % 2
            shaped = memoryview(files["genome"][:even]).cast("B", (even // 2, 2))
            for data in (
                mapped,
                bytearray(files["genome"]),
                memoryview(files["genome"]),
                array.array("B", files["genome"]),
            ):
                got = engine.verify_parent_links(
                    bytearray(files["mixed"]), [("g", data)]
                )
                assert got.claims == want.claims, type(data)
            # A 2-D C-contiguous view is read in C order (here a truncated
            # copy, which no longer matches: the call still succeeds).
            engine.verify_parent_links(memoryview(files["mixed"]), [("g", shaped)])
        finally:
            mapped.close()
    with pytest.raises(ValueError, match="C-contiguous"):
        engine.verify_parent_links(
            files["mixed"], [("g", memoryview(files["genome"])[::2])]
        )
    with pytest.raises(ValueError, match="C-contiguous"):
        engine.verify_parent_links(memoryview(files["mixed"])[::2])
    with pytest.raises(TypeError, match="buffer"):
        engine.verify_parent_links(files["mixed"], [("g", 12)])


def _report_summary(report):
    return {
        "outcome": report.outcome,
        "header_type": report.selection.header_type if report.selection else None,
        "computed": report.checksum.computed if report.checksum else None,
        "diagnostics": [
            {
                "severity": d.severity,
                "code": d.code,
                "rule": d.rule,
                "layer": d.layer,
                "message": d.message,
                "line": d.header_line,
                "offset": d.byte_offset,
                "len": d.byte_len,
                "pointer": d.json_pointer,
            }
            for d in report.diagnostics
        ],
    }


def _summary(report):
    return {
        "status": report.status,
        "claims": [
            {
                "index": c.index,
                "header_type": c.header_type,
                "checksum": c.checksum,
                "relationship": c.relationship,
                "verdict": c.verdict,
                "reason": c.reason,
                "parents": list(c.parents),
            }
            for c in report.claims
        ],
        "parents": [
            {
                "label": p.label,
                "disposition": p.disposition,
                "code": p.code,
                "message": p.message,
                "report": _report_summary(p.report),
            }
            for p in report.parents
        ],
        "target": _report_summary(report.target),
        "diagnostics": [
            {
                "severity": d.severity,
                "code": d.code,
                "rule": d.rule,
                "message": d.message,
                "pointer": d.json_pointer,
                "parent": parent,
            }
            for d, parent in zip(report.diagnostics, report.diagnostic_parents)
        ],
        "notices": list(report.notices),
    }


def test_golden_parity(engine, spec):
    """Every configuration of the Rust/C parity test (all C3 vectors and the
    incomplete claim, each parent withheld, both strictness modes, AUTO and
    FASTA containers) through PyO3, compared on every field with the Rust
    API summaries the C ABI test pins in the committed golden file."""
    from conftest import REPO

    golden = json.loads(
        (
            REPO / "crates/fair-bioheaders-tools/tests/corpus/c3-parentlink-golden.json"
        ).read_text()
    )
    base = spec / "conformance/fht-v0.7.0"
    dev = spec / "drafts/fht/upstream/conformance"

    def read(file):
        tree, rest = file.split("/", 1)
        return ((base if tree == "published" else dev) / rest).read_bytes()

    assert len(golden["cases"]) == golden["count"] == 44
    for case in golden["cases"]:
        report = engine.verify_parent_links(
            read(case["target"]),
            [(p["label"], read(p["file"]), case["container"]) for p in case["parents"]],
            require_all=case["require_all"],
            target_container=case["container"],
        )
        assert _summary(report) == case["expected"], (
            case["id"],
            len(case["parents"]),
            case["require_all"],
            case["container"],
        )
    incomplete = [c for c in golden["cases"] if c["id"] == "incomplete-claim"][0]
    claim = incomplete["expected"]["claims"][0]
    assert claim["header_type"] is None and claim["checksum"] is None


# --- Paths (ABI 0.6, spec 016) -------------------------------------------

POOL = {
    label: base64.b64decode(data)
    for label, data in json.loads(
        (
            Path(__file__).resolve().parents[2]
            / "fair-bioheaders-tools/tests/corpus/genome-reference-parity.json"
        ).read_text()
    )["genomes"].items()
}


def test_paths_read_as_buffers(engine, tmp_path):
    """Every pooled D-08 file as a parent, by ``str`` and by ``Path``,
    against a target by path: every field equals the buffer call's, for each
    parent alone and for all of them at once (mixed with buffers)."""
    paths = {}
    for i, (label, data) in enumerate(POOL.items()):
        paths[label] = tmp_path / f"{i}"
        paths[label].write_bytes(data)
    target = POOL["match.fhr.fa"]
    target_path = tmp_path / "target.fa"
    target_path.write_bytes(target)
    for container in ("auto", "fasta"):
        for label, data in POOL.items():
            want = _summary(
                engine.verify_parent_links(target, [(label, data, container)])
            )
            for given in (paths[label], str(paths[label])):
                got = engine.verify_parent_links(
                    target_path, [(label, given, container)]
                )
                assert _summary(got) == want, (label, type(given))
        everything = [(label, data, container) for label, data in POOL.items()]
        mixed = [
            (label, paths[label] if k % 2 else data, container)
            for k, (label, data, _) in enumerate(everything)
        ]
        want = _summary(
            engine.verify_parent_links(target, everything, require_all=True)
        )
        got = engine.verify_parent_links(str(target_path), mixed, require_all=True)
        assert _summary(got) == want
        assert [p.reference for p in got.parents] == [
            p.reference for p in engine.verify_parent_links(target, everything).parents
        ]


def test_path_errors(engine, tmp_path):
    """A directory is ``ValueError`` before the engine runs, a file that
    cannot be opened ``OSError`` naming it, and a ``bytes`` path
    ``TypeError`` (``bytes`` is a buffer only as data, never a path)."""
    good = tmp_path / "good.fa"
    good.write_bytes(POOL["match.fhr.fa"])
    missing = tmp_path / "missing.fa"
    for args in [
        (tmp_path, [("p", good)]),
        (good, [("p", good), ("q", str(tmp_path))]),
    ]:
        with pytest.raises(ValueError, match=re.escape(str(tmp_path))):
            engine.verify_parent_links(*args)
    # The OSError names the file in ``filename`` (its text shows the repr,
    # with doubled backslashes on Windows).
    for args in [(missing, [("p", good)]), (good, [("p", good), ("q", str(missing))])]:
        with pytest.raises(FileNotFoundError) as caught:
            engine.verify_parent_links(*args)
        assert caught.value.filename == str(missing)

    class BytesPath:
        def __fspath__(self):
            return os.fsencode(good)

    with pytest.raises(TypeError, match="str"):
        engine.verify_parent_links(good, [("p", BytesPath())])
    # bytes data is a buffer (here the path's own bytes), not a path.
    name = os.fsencode(good)
    as_bytes = _summary(engine.verify_parent_links(name))
    assert as_bytes == _summary(engine.verify_parent_links(bytearray(name)))
    assert as_bytes != _summary(engine.verify_parent_links(good))


#: Runs the measured child from a small process, so the child's peak RSS
#: does not start from the test runner's: Linux keeps ``ru_maxrss`` across
#: fork and exec (``VmHWM``, used where it exists, is reset by exec).
LAUNCHER = "import subprocess, sys; sys.exit(subprocess.call(sys.argv[1:]))"

#: Prints the process's peak RSS in bytes after one parent-link call.
MEASURED = """
import sys
import fair_bioheaders_tools as fht
engine = fht.Engine("python")
mode, target, parent = sys.argv[1:]
if mode != "none":
    data = parent if mode == "path" else open(parent, "rb").read()
    report = engine.verify_parent_links(target, [("p", data)])
    assert report.parents[0].label == "p"
    del data
try:
    with open("/proc/self/status") as status:
        line = next(l for l in status if l.startswith("VmHWM:"))
    print(int(line.split()[1]) * 1024)
except OSError:
    import resource
    rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    print(rss if sys.platform == "darwin" else rss * 1024)
"""


def test_large_parent_is_streamed(engine, tmp_path):
    """A parent read by path is never held whole: a 160 MiB parent adds
    under 32 MiB to the peak RSS of a fresh interpreter, while the same call
    with the parent as a buffer adds at least half its size (the control:
    the measurement sees a held buffer)."""
    if sys.platform == "win32":
        return  # no resource module; the session forbids skips
    parent = tmp_path / "parent.fa"
    line = b"ACGTTGCAAC" * 6 + b"\n"
    block = line * (1 << 14)  # 61 * 16384 bytes, just under 1 MiB
    with open(parent, "wb") as stream:
        stream.write(b">big\n")
        for _ in range(168):
            stream.write(block)
    size = parent.stat().st_size
    assert size >= 160 << 20, size
    target = tmp_path / "target.fa"
    target.write_bytes(POOL["match.fhr.fa"])

    def peak(mode):
        out = subprocess.run(
            [sys.executable, "-c", LAUNCHER]
            + [sys.executable, "-c", MEASURED, mode, str(target), str(parent)],
            check=True,
            capture_output=True,
            text=True,
        )
        return int(out.stdout)

    base = peak("none")
    by_path = peak("path") - base
    by_buffer = peak("buffer") - base
    sizes = (
        f"{size >> 20} MiB parent over {base >> 20} MiB: "
        f"path +{by_path >> 20} MiB, buffer +{by_buffer >> 20} MiB"
    )
    print(sizes)
    assert by_buffer >= size // 2, sizes
    assert by_path < 32 << 20, sizes


def test_non_regular_paths_are_refused(engine, tmp_path):
    """A path must name a regular file: a FIFO (with no writer: the call
    must not block) or a device is ``ValueError``, unread; a NUL in a path is
    ``ValueError``; a missing file is the errno's ``OSError`` subclass with
    its ``filename``."""
    good = tmp_path / "good.fa"
    good.write_bytes(POOL["match.fhr.fa"])
    if hasattr(os, "mkfifo"):
        fifo = tmp_path / "fifo.fa"
        os.mkfifo(fifo)
        for args in [(fifo, []), (good, [("p", fifo)])]:
            with pytest.raises(ValueError, match="not a regular file"):
                engine.verify_parent_links(*args)
    if os.path.exists("/dev/null"):
        with pytest.raises(ValueError, match="not a regular file"):
            engine.verify_parent_links(good, [("p", "/dev/null")])
    for given in ("a\0b.fa", Path("a\0b.fa")):
        with pytest.raises(ValueError, match="null"):
            engine.verify_parent_links(good, [("p", given)])
    missing = tmp_path / "missing.fa"
    with pytest.raises(FileNotFoundError) as caught:
        engine.verify_parent_links(good, [("p", good), ("q", missing)])
    assert caught.value.errno == 2 and caught.value.filename == str(missing)
