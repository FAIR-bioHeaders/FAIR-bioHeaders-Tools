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

import pytest
from conftest import ALLOWED_OMISSION, REPO, missing_corpus_allowed

import fair_bioheaders_tools as fht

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
}
# The reference raises TypeError; the engine reports (deliberate).
RAISE_DIVERGENCES = {
    "mutation/derivedfrom-int",
    "mutation/derivedfrom-float",
    "mutation/derivedfrom-negative",
    "mutation/derivedfrom-true",
}
EXPECTED = {
    "entries": 2371,
    "inexact": 22,
    "limits": 1,
    "divergences": 9,
    "raise_divergences": 4,
}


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
    if entry["target"] in RAISE_DIVERGENCES:
        assert result.status == "report", label
        assert entry["raises"]["type"] == "TypeError", label
        assert result.report["schema"]["ok"] is False, label
        tally["raise_divergences"] += 1
        return
    if entry["target"] in READER_DIVERGENCES:
        assert result.status == "report" and result.report["yaml"]["ok"] is False, label
        assert entry["report"]["yaml"]["ok"] is True, label
        tally["divergences"] += 1
        return
    if "raises" in entry:
        assert result.status == "raised", label
        expected = entry["raises"]
        if result.raised["type"] == "YAMLError":
            assert expected["type"] in PYYAML, label
        else:
            assert result.raised["type"] == expected["type"], label
        if result.raised["exact"]:
            assert result.raised["message"] == expected["message"], label
        return
    assert result.status == "report", label
    reference = entry["report"]
    for field in reference:
        if field in result.inexact:
            assert result.report[field]["ok"] is False, label
            assert reference[field]["ok"] is False, label
            tally["inexact"] += 1
        else:
            assert result.report[field] == reference[field], (label, field)
    assert set(result.report) == set(reference), label


def test_header_report_matches_the_manifest(engine, tmp_path):
    entries = MANIFEST["entries"]
    assert len(entries) == MANIFEST["count"] == EXPECTED["entries"]
    label = MANIFEST["reference"]["target_label"]
    tally = {"limits": 0, "inexact": 0, "divergences": 0, "raise_divergences": 0}
    paths = 0
    for index, entry in enumerate(entries):
        target = _target(entry)
        genome = None
        name = entry.get("genome")
        if name is not None:
            genome = (name, base64.b64decode(MANIFEST["genomes"][name]))
        result = engine.gff3_header_report(target, genome, label=label)
        _compare(f"{entry['target']} + {name}", result, entry, tally)
        if index % 9 == 0:
            # The path forms: the target and the genome read from files whose
            # paths are the labels the reference was given.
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
    assert tally["raise_divergences"] == EXPECTED["raise_divergences"]
    assert paths >= 200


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
