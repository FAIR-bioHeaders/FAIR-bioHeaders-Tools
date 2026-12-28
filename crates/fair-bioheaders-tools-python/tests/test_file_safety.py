# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The wrapper against the engine's shared file-safety cases (specs/021
contracts/host-file-safety.md FS-12, profile ``replace-or-in-place``): path
outputs of strip and combine, both those the engine writes (path inputs) and
those the wrapper writes itself (everything else).

``python test_file_safety.py CASE WRITER`` runs one case in this process, for
the cases about its standard output."""

import errno
import io
import json
import os
import stat
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

import fair_bioheaders_tools as fht
import pytest

REPO = Path(__file__).resolve().parents[3]
DATA = REPO / "crates/fair-bioheaders-tools/tests/data/file-safety"
EXAMPLE = REPO / "examples/example.fhr.fasta"
BODY = b">s\nTTTT\n"


class BytesPath:
    """A path object whose ``__fspath__`` is ``bytes`` (F8)."""

    def __init__(self, path):
        self.path = os.fsencode(path)

    def __fspath__(self):
        return self.path


# ------------------------------------------------------------ the shared cases


def _can_link():
    with tempfile.TemporaryDirectory() as scratch:
        try:
            os.symlink("target", os.path.join(scratch, "link"))
        except OSError:
            return False
        return True


def _writes_into_read_only_directories():
    with tempfile.TemporaryDirectory() as scratch:
        inside = os.path.join(scratch, "ro")
        os.mkdir(inside)
        os.chmod(inside, 0o555)
        try:
            with open(os.path.join(inside, "file"), "wb"):
                return True
        except OSError:
            return False
        finally:
            os.chmod(inside, 0o755)


HOLDS = {
    "unix": os.name == "posix",
    "linux": sys.platform == "linux",
    "macos": sys.platform == "darwin",
    "windows": os.name == "nt",
    "windows-surrogate": os.name == "nt",
    "non-utf8": sys.platform == "linux",
    "needs-symlink-privilege": _can_link(),
    "root-skips": not _writes_into_read_only_directories(),
    "unicode-version-sensitive": True,
}


def _strip(source):
    def call(case_input, output):
        return fht.Engine().strip(source(case_input), container="fasta", output=output)

    return call


def _combine(arguments):
    def call(case_input, output):
        metadata, sequence = arguments(case_input)
        return fht.Engine().combine(
            metadata,
            sequence,
            metadata_container="fasta",
            container="fasta",
            output=output,
        )

    return call


#: The writers for a case, each given the path of the case's input (or of a
#: file with the bytes to write) and the output.
WRITERS = {
    "strip-path": _strip(lambda p: p),
    "strip-bytes": _strip(lambda p: Path(p).read_bytes()),
    "strip-file-object": _strip(lambda p: io.BytesIO(Path(p).read_bytes())),
    "combine-path": _combine(lambda p: (EXAMPLE, p)),
    "combine-bytes": _combine(lambda p: (EXAMPLE, Path(p).read_bytes())),
    "combine-metadata-path": _combine(lambda p: (p, BODY)),
}
#: What a case with an `input` is about: calls that are given its path.
WITH_INPUT = ["strip-path", "combine-path", "combine-metadata-path"]
WITHOUT_INPUT = [
    "strip-path",
    "strip-bytes",
    "strip-file-object",
    "combine-path",
    "combine-bytes",
]


def _cases():
    document = json.loads((DATA / "cases.json").read_text(encoding="utf-8"))
    for case in document["cases"]:
        if case["profile"] == "replace-only" or "hook" in case:
            continue
        if all(HOLDS[tag] for tag in case["tags"]):
            for writer in WITH_INPUT if "input" in case["call"] else WITHOUT_INPUT:
                yield case, writer


CASES = list(_cases())


def _name(name):
    if isinstance(name, str):
        return name
    if "bytes_hex" in name:
        return os.fsdecode(bytes.fromhex(name["bytes_hex"]))
    if "utf16_hex" in name:
        raw = bytes.fromhex(name["utf16_hex"])
        return raw.decode("utf-16-be", "surrogatepass")
    return name["absolute"]


def _path(directory, name):
    """Joined as written: ``..`` and a separator at the end stay."""
    return os.path.join(directory, _name(name))


def _link_text(name):
    text = _name(name)
    return text.replace("/", "\\") if os.name == "nt" else text


def _set_up(directory, case):
    for step in case["setup"]:
        at, op = _path(directory, step["path"]), step["op"]
        if op == "dir":
            os.mkdir(at)
        elif op == "file":
            Path(at).write_bytes(step["bytes"].encode())
        elif op == "symlink":
            to = _link_text(step["to"])
            is_directory = os.path.isdir(os.path.join(os.path.dirname(at), to))
            os.symlink(to, at, target_is_directory=is_directory)
        elif op == "hardlink":
            os.link(_path(directory, step["to"]), at)
        elif op == "fifo":
            os.mkfifo(at)
        elif op == "device":
            os.symlink("/dev/null", at)
        elif op == "readonly-attr":
            os.chmod(at, stat.S_IREAD)
        else:
            assert op == "chmod", op
        if "mode" in step and os.name != "nt":
            mode = int(step["mode"], 8)
            os.chmod(at, mode)
            assert stat.S_IMODE(os.stat(at).st_mode) == mode


def _entry(path):
    """Kind, permission bits and content, links not followed; or None."""
    try:
        status = os.lstat(path)
    except OSError:
        return None
    mode = stat.S_IMODE(status.st_mode)
    if stat.S_ISLNK(status.st_mode):
        return "link", mode, os.readlink(path)
    if stat.S_ISREG(status.st_mode):
        return "file", mode, Path(path).read_bytes()
    return ("dir" if stat.S_ISDIR(status.st_mode) else "other"), mode, None


def _tree(directory):
    found = {}
    for at, directories, files in os.walk(directory):
        for name in directories + files:
            path = os.path.join(at, name)
            found[path] = _entry(path)
    return found


def _outcome(call):
    try:
        result = call()
    except OSError:
        return "io"
    except ValueError as error:
        text = str(error)
        if "is the input file" in text or "must differ from the input files" in text:
            return "same-file"
        return "bad-options"
    assert result.status in ("stripped", "written"), result
    return "ok"


def _perform(directory, case, writer):
    call = case["call"]
    with tempfile.TemporaryDirectory() as own:
        if "input" in call:
            source = _path(directory, call["input"])
        else:
            source = os.path.join(own, "in.fa")
            Path(source).write_bytes(call["bytes"].encode())
        target = _path(directory, call["target"])
        return _outcome(lambda: WRITERS[writer](source, target))


def _wrote(writer, got, wanted):
    """A combined file is a header, then the bytes."""
    if writer.startswith("combine"):
        return got.startswith(b";~") and got.endswith(wanted)
    return got == wanted


def _run(directory, case, writer):
    _set_up(directory, case)
    before = _tree(directory)
    expect = case["expect"]
    received = []
    fifos = [p for p, entry in before.items() if entry[0] == "other"]
    reader = None
    if fifos:
        reader = threading.Thread(
            target=lambda: received.append(Path(fifos[0]).read_bytes()), daemon=True
        )
        reader.start()
    try:
        assert _perform(directory, case, writer) == expect["result"]
        if reader is not None:
            reader.join(timeout=30)
        strays = [
            p
            for p in _tree(directory)
            if os.path.basename(p).startswith(".") and ".fh" in os.path.basename(p)
        ]
        assert not strays
        for check in expect.get("fs", []):
            at = _path(directory, check["path"])
            now = _entry(at)
            if check.get("unchanged"):
                assert now is not None and now == before.get(at), at
            if "exists" in check:
                assert (now is not None) == check["exists"], at
            if "bytes" in check:
                wanted = check["bytes"].encode()
                got = received[0] if now[0] == "other" else Path(at).read_bytes()
                written = check["bytes"] == case["call"]["bytes"]
                assert got == wanted or (written and _wrote(writer, got, wanted)), at
            if "mode" in check:
                assert oct(now[1]) == oct(int(check["mode"], 8)), at
            if "is_link" in check:
                assert (now[0] == "link") == check["is_link"], at
            if "link_to" in check:
                assert now[2] == _link_text(check["link_to"]), at
    finally:
        for path, entry in before.items():
            if entry[0] in ("dir", "file") and os.path.lexists(path):
                os.chmod(path, 0o755)


@pytest.mark.parametrize(
    "case, writer", CASES, ids=[f"{case['id']}-{writer}" for case, writer in CASES]
)
def test_shared_case(tmp_path, case, writer):
    if case["call"]["target"] != {"absolute": "/dev/stdout"}:
        _run(str(tmp_path), case, writer)
        return
    # What the standard output is decides what /dev/stdout names: a pipe.
    done = subprocess.run(
        [sys.executable, __file__, case["id"], writer],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        cwd=str(tmp_path),
        timeout=120,
    )
    assert done.returncode == 0, done.stderr.decode()
    assert _wrote(writer, done.stdout, case["call"]["bytes"].encode())


def test_the_shared_cases_ran():
    """No case is lost to a tag or a profile this file reads wrongly."""
    ran = {case["id"] for case, _ in CASES}
    # Only a Windows user may lack the privilege; CI's has it.
    assert HOLDS["needs-symlink-privilege"] or not os.environ.get("CI")
    assert {"new-target", "existing-target", "write-over-the-input-by-path"} <= ran
    if sys.platform == "linux":
        assert len(ran) >= (26 if HOLDS["root-skips"] else 24), sorted(ran)


# ------------------------------------------------------- descriptor paths (D5)


def test_descriptor_numbers_are_the_engines():
    """The table the engine's own test reads (SC-009)."""
    document = json.loads((DATA / "descriptor-numbers.json").read_text("utf-8"))
    assert len(document["paths"]) >= 20
    for row in document["paths"]:
        path = row["path"] + row.get("digit", "") * row.get("times", 0)
        want = None if os.name == "nt" else row["number"]
        assert fht._descriptor_number(path) == want, path[:40]


def test_a_number_past_any_descriptor_is_an_ordinary_path(engine):
    """5,000 digits raised Python's integer-string ``ValueError``."""
    for digits in (10, 11, 5000):
        path = "/dev/fd/" + "9" * digits
        with pytest.raises(OSError) as raised:
            engine.strip(BODY, output=path)
        # An ordinary path's error has the path; a descriptor's has not.
        assert raised.value.filename == path
        if sys.platform == "linux" and digits < 5000:
            assert isinstance(raised.value, FileNotFoundError)


def test_a_number_that_is_not_open(engine):
    if os.name == "nt":
        return  # the session forbids skips; no /dev/fd
    for number in (2**31, 2**32 - 1):
        with pytest.raises(OSError, match=f"/dev/fd/{number}: Bad file") as raised:
            engine.strip(BODY, output=f"/dev/fd/{number}")
        assert raised.value.errno == errno.EBADF


# ----------------------------------------------------------------- the wrapper


@pytest.mark.parametrize("writer", WITHOUT_INPUT)
def test_paths_whose_fspath_is_bytes(tmp_path, writer):
    source, output = tmp_path / "in.fa", tmp_path / "out.fa"
    source.write_bytes(BODY)
    if writer.endswith("-path"):
        WRITERS[writer](BytesPath(source), BytesPath(output))
    else:
        WRITERS[writer](source, BytesPath(output))
    assert _wrote(writer, output.read_bytes(), BODY)
    if os.name != "nt":
        with open(tmp_path / "stream", "wb") as stream:
            name = BytesPath(f"/dev/fd/{stream.fileno()}")
            WRITERS[writer](source, name)
        assert _wrote(writer, (tmp_path / "stream").read_bytes(), BODY)


@pytest.mark.parametrize("writer", WITHOUT_INPUT)
def test_an_output_that_ends_in_a_separator_replaces_nothing(tmp_path, writer):
    """``new.fa/`` created ``new.fa``."""
    source = tmp_path / "in.fa"
    source.write_bytes(BODY)
    (tmp_path / "old.fa").write_bytes(b"old\n")
    names = ["old.fa/", "new.fa/"]
    if os.name != "nt":  # Windows itself reads `new.fa/.` as `new.fa`
        names.append("new.fa/.")
    if HOLDS["needs-symlink-privilege"]:
        os.symlink("new.fa/", tmp_path / "link")
        names += ["link", "link/"]
    before = _tree(tmp_path)
    for name in names:
        with pytest.raises(OSError):
            WRITERS[writer](source, os.path.join(tmp_path, name))
        assert _tree(tmp_path) == before, name


@pytest.mark.parametrize("writer", WITHOUT_INPUT)
def test_a_new_output_has_the_usual_permissions(tmp_path, writer):
    """The wrapper's own outputs were 0600, whatever the umask."""
    source = tmp_path / "in.fa"
    source.write_bytes(BODY)
    (tmp_path / "usual").touch()
    WRITERS[writer](source, tmp_path / "out.fa")
    assert (tmp_path / "out.fa").stat().st_mode == (tmp_path / "usual").stat().st_mode


@pytest.mark.parametrize("writer", ["strip-bytes", "combine-bytes"])
def test_the_temporary_name(tmp_path, monkeypatch, writer):
    """FS-5: ``.NAME.fhstrip-XXXXXX``, 16 attempts, the output named in the
    error, and nobody else's file touched."""
    source, output = tmp_path / "in.fa", tmp_path / "out.fa"
    source.write_bytes(BODY)
    seen = []
    replace = os.replace
    monkeypatch.setattr(
        os, "replace", lambda a, b: (seen.append(os.path.basename(a)), replace(a, b))
    )
    WRITERS[writer](source, output)
    (name,) = seen
    assert name.startswith(".out.fa.fhstrip-") and len(name) == 16 + 6
    assert set(name[16:]) <= set("abcdefghijklmnopqrstuvwxyz0123456789")

    taken = tmp_path / ".out.fa.fhstrip-aaaaaa"
    taken.write_bytes(b"kept")
    asked = []
    monkeypatch.setattr(fht, "_random_suffix", lambda: asked.append(1) or "aaaaaa")
    output.write_bytes(b"old\n")
    with pytest.raises(FileExistsError, match="out.fa") as raised:
        WRITERS[writer](source, output)
    assert len(asked) == 16 and raised.value.filename == str(output)
    assert taken.read_bytes() == b"kept" and output.read_bytes() == b"old\n"


@pytest.mark.parametrize("step", ["replace", "fsync", "fchmod"])
@pytest.mark.parametrize("writer", ["strip-bytes", "combine-bytes"])
def test_a_failed_step_leaves_no_file(tmp_path, monkeypatch, writer, step):
    if step == "fchmod" and os.name == "nt":
        return  # the session forbids skips; not called there
    source, output = tmp_path / "in.fa", tmp_path / "out.fa"
    source.write_bytes(BODY)
    output.write_bytes(b"old\n")
    before = _tree(tmp_path)

    def fails(*_):
        raise PermissionError(errno.EACCES, "Permission denied", "another name")

    monkeypatch.setattr(os, step, fails)
    with pytest.raises(PermissionError) as raised:
        WRITERS[writer](source, output)
    assert raised.value.filename == str(output)
    assert _tree(tmp_path) == before


if __name__ == "__main__":
    wanted = [c for c, w in CASES if [c["id"], w] == sys.argv[1:]]
    with tempfile.TemporaryDirectory() as scratch:
        _run(scratch, wanted[0], sys.argv[2])
