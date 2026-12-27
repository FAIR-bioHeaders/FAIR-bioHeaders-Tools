# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""The GFF3 header report (ABI 0.4) through the installed binding.

Every entry of ``gff3-header-report-parity.json`` (the reference's
``bioheaders.gff3.header_report`` results) is run through
:meth:`Engine.gff3_header_report`, from a buffer and from a path, and
compared with the reference's dict field for field, as the Rust lane
``tests/header_report_parity.rs`` does: messages listed in ``inexact`` are
compared by outcome only, a raise by type (any PyYAML class for
``YAMLError``) and, when exact, by text. The pinned counts are the Rust
lane's."""

import base64
import json
import os
import shutil
from pathlib import Path

import fair_bioheaders_tools as fht
import pytest
from conftest import ALLOWED_OMISSION, REPO, missing_corpus_allowed

CORPUS = REPO / "crates/fair-bioheaders-tools/tests/corpus"
MANIFEST = json.loads((CORPUS / "gff3-header-report-parity.json").read_text())
ENVS = {"spec-34bbe21a": "FH_SPEC_34BBE21A", "spec-v060": "FH_SPEC_V060"}
PYYAML = {
    "YAMLError",
    "MarkedYAMLError",
    "ScannerError",
    "ParserError",
    "ComposerError",
    "ConstructorError",
    "ReaderError",
}
READER_DIVERGENCES = {
    "mutation/bom-in-header",
    "mutation/yaml-lone-surrogate",
    "mutation/yaml-flow-unindented",
    # PyYAML reads `[1, ?2.5]` as a sequence holding a mapping; the engine
    # refuses a flow collection PyYAML reads as other values.
    "mutation/yaml-flow-question-adjacent",
}
# Headers with a number Python reads as another value (``python-number``):
# the reference judges Python's float, the engine the exact number, so the
# schema verdict itself may differ and the report marks ``schema`` inexact.
SCHEMA_VERDICT_TARGETS = {"mutation/number-complete-single-excess"}
EXPECTED = {
    "entries": 2437,
    "inexact": 44,
    "limits": 1,
    "divergences": 12,
    # The reference raises TypeError, the engine reports and says so
    # (``reference_raises``): a truthy non-iterable derivedFrom.
    "reference_raises": 5,
    "schema_verdicts": 3,
}
# Tools-Python header_report's key order.
REFERENCE_KEYS = [
    "present",
    "header_type",
    "placement",
    "yaml",
    "checksum",
    "schema",
    "genome_link",
    "genome_match",
    "genome_detail",
    "warnings",
]


def _target(entry):
    if entry.get("embedded"):
        return base64.b64decode(MANIFEST["files"][entry["target_sha256"]])
    rel = entry["target"]
    if rel.startswith("{REPO}/"):
        return (REPO / rel[len("{REPO}/") :]).read_bytes()
    corpus, _, rest = rel[len("{CORP}/") :].partition("/")
    base = os.environ.get(ENVS[corpus])
    path = Path(base) / rest if base else None
    if path is None or not path.exists():
        if missing_corpus_allowed():
            pytest.skip(ALLOWED_OMISSION)
        pytest.fail(f"unresolvable {rel}: set FH_SPEC_34BBE21A/FH_SPEC_V060")
    return path.read_bytes()


def _compare(label, result, entry, tally):
    if result.status == "limit":
        tally["limits"] += 1
        return
    if result.reference_raises is not None:
        assert result.status == "report" and not result.exact, label
        assert result.reference_raises == entry["raises"], label
        tally["reference_raises"] += 1
        return
    if entry["target"] in READER_DIVERGENCES:
        assert result.status == "report" and result.report["yaml"]["ok"] is False, label
        assert entry["report"]["yaml"]["ok"] is True, label
        tally["divergences"] += 1
        return
    if "raises" in entry:
        assert result.status == "raised", label
        expected = entry["raises"]
        assert not result.exact, label
        if result.raised["type"] == "YAMLError":
            assert expected["type"] in PYYAML, label
        else:
            assert result.raised["type"] == expected["type"], label
        if result.raised["exact"]:
            assert result.raised["message"] == expected["message"], label
        return
    assert result.status == "report", label
    reference = entry["report"]
    assert list(result.report) == REFERENCE_KEYS, label
    if not result.inexact:
        assert result.exact, label
        # Types too: JSON tells True from 1 and None from "".
        assert json.dumps(result.report, sort_keys=True) == json.dumps(
            reference, sort_keys=True
        ), label
    for field in reference:
        if field in result.inexact:
            assert result.report[field]["ok"] is False, label
            if field == "schema" and entry["target"] in SCHEMA_VERDICT_TARGETS:
                tally["schema_verdicts"] += 1
            else:
                assert reference[field]["ok"] is False, label
            tally["inexact"] += 1
        else:
            assert result.report[field] == reference[field], (label, field)
    assert set(result.report) == set(reference), label


def test_native_header_report_keys_are_in_document_order(engine):
    report = engine._native.gff3_header_report("x.gff3", b"##gff-version 3\n", None)
    assert list(report) == [
        "status",
        "report",
        "inexact",
        "reference_raises",
        "raised",
        "diagnostic",
    ]


def test_header_report_matches_the_manifest(engine, tmp_path):
    entries = MANIFEST["entries"]
    assert len(entries) == MANIFEST["count"] == EXPECTED["entries"]
    label = MANIFEST["reference"]["target_label"]
    tally = {
        "limits": 0,
        "inexact": 0,
        "divergences": 0,
        "reference_raises": 0,
        "schema_verdicts": 0,
    }
    paths = 0
    for index, entry in enumerate(entries):
        target = _target(entry)
        genome = None
        name = entry.get("genome")
        if name is not None:
            genome = (name, base64.b64decode(MANIFEST["genomes"][name]))
        result = engine.gff3_header_report(target, genome, label=label)
        _compare(f"{entry['target']} + {name}", result, entry, tally)
        # The path form, for every entry: the target and the genome read from
        # files whose paths are the labels the reference was given.
        work = tmp_path / str(index)
        work.mkdir()
        (work / label).write_bytes(target)
        cwd = os.getcwd()
        os.chdir(work)
        try:
            if name is not None:
                Path(name).parent.mkdir(parents=True, exist_ok=True)
                Path(name).write_bytes(genome[1])
            by_path = engine.gff3_header_report(label, name)
        finally:
            os.chdir(cwd)
            shutil.rmtree(work)
        assert by_path == result, entry["target"]
        paths += 1
    assert tally["inexact"] == EXPECTED["inexact"]
    assert tally["limits"] == EXPECTED["limits"]
    assert tally["divergences"] == EXPECTED["divergences"]
    assert tally["reference_raises"] == EXPECTED["reference_raises"]
    assert tally["schema_verdicts"] == EXPECTED["schema_verdicts"]
    assert paths == len(entries)


def test_undecodable_paths_and_labels(engine, tmp_path):
    """Path text that is not UTF-8 (surrogate-escaped str, bytes, PathLike)
    is a label as the reference prints it, and is opened as given where the
    filesystem allows such a name (not on macOS or Windows)."""
    valid = next(
        _target(e)
        for e in MANIFEST["entries"]
        if e.get("embedded")
        and "genome" not in e
        and e.get("report", {}).get("genome_link", {}).get("ok") is True
    )
    broken = b"\x1f\x8b"  # a truncated gzip member: the label is in the message
    name = "\udcff\udcfe.gff3"
    expected = f"Invalid gzip input {name}: truncated gzip member"
    for given in (name, Path(name)):
        result = engine.gff3_header_report(broken, label=given)
        assert result.report["placement"]["message"] == expected
    if os.name == "posix":
        result = engine.gff3_header_report(broken, label=os.fsencode(name))
        assert result.report["placement"]["message"] == expected
    genome_name = "g\udcff.fa"
    result = engine.gff3_header_report(valid, (genome_name, b">s\nACGT\n"))
    assert result.report["genome_detail"].startswith(genome_name)
    assert fht.container_for_name("a\udcff.fa") == "fasta"
    if os.name == "posix":
        assert fht.container_for_name(os.fsencode("a\udcff.gff3")) == "gff3"
    # The same through files, where the filesystem takes the names.
    target = tmp_path / name
    genome = tmp_path / genome_name
    try:
        target.write_bytes(broken)
        genome.write_bytes(b">s\nACGT\n")
    except (OSError, UnicodeError):
        return  # macOS (APFS) and Windows refuse undecodable names
    expected = f"Invalid gzip input {target}: truncated gzip member"
    for source in (str(target), target):
        result = engine.gff3_header_report(source)
        assert result.report["placement"]["message"] == expected
    result = engine.gff3_header_report(valid, str(genome))
    assert result.report["genome_match"] == "not checked"
    assert result.report["genome_detail"].startswith(str(genome))


def test_placeholder_never_matches_a_real_label(engine):
    # An undecodable label goes through the engine as a placeholder; a
    # different, decodable label that looks like one must stay as given.
    valid = next(
        _target(e)
        for e in MANIFEST["entries"]
        if e.get("embedded")
        and "genome" not in e
        and e.get("report", {}).get("genome_link", {}).get("ok") is True
        and "derivedFrom"
        in base64.b64decode(MANIFEST["files"][e["target_sha256"]]).decode(
            "utf-8", "replace"
        )
    )
    for lookalike in ("\x00fh-label-0\x00.txt", "\x00fh-label-0\x00.fa"):
        result = engine.gff3_header_report(
            valid, (lookalike, b">c\nACGT\n"), label="a\udcffb"
        )
        assert result.report["genome_detail"].startswith(lookalike), result.report
        assert "a\udcffb" not in result.report["genome_detail"]


def test_container_for_name():
    assert fht.container_for_name("genome.fa") == "fasta"
    assert fht.container_for_name(Path("g/genome.FASTA.gz")) == "fasta"
    assert fht.container_for_name("x.gff") == "gff3"
    assert fht.container_for_name("x.gfa.bgz") == "gfa"
    assert fht.container_for_name("genome.txt") is None
    assert fht.container_for_name(".fa") is None


def test_missing_genome_path_is_read_only_when_the_link_passes(engine, tmp_path):
    valid = next(
        e
        for e in MANIFEST["entries"]
        if e.get("embedded")
        and "genome" not in e
        and e.get("report", {}).get("genome_link", {}).get("ok") is True
    )
    data = _target(valid)
    with pytest.raises(OSError):
        engine.gff3_header_report(data, str(tmp_path / "absent.fa"))
    # An unsupported name is never opened.
    result = engine.gff3_header_report(data, str(tmp_path / "absent.txt"))
    assert result.report["genome_match"] == "not checked"
    assert result.report["genome_detail"].endswith(": unsupported file type")
    # A failing link never reads the genome.
    broken = b"##gff-version 3\n#~a: b: c\n"
    result = engine.gff3_header_report(broken, str(tmp_path / "absent.fa"))
    assert result.report["genome_match"] is None


def test_arguments(engine):
    with pytest.raises(TypeError):
        engine.gff3_header_report(42)
    with pytest.raises(ValueError):
        engine._native.gff3_header_report("x", b"", ("g.fa", "metadata-yaml", b""))
    result = engine.gff3_header_report(b"")
    assert result.status == "report" and result.report["present"] is False
    assert result.exact
