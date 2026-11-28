# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""NPP prototype report layer separation (FAIR-bioHeaders-Tools#169, PR-A).

Every check pins an acceptance behavior of the report, not a message: layers
are decided independently (tampering must fail integrity while schema stays
valid), unsupported contracts are refused explicitly, absent parent candidates
are reported as not-run and never as a pass, builds are deterministic, revision
binding survives an in-flight swap, and the profile constants carry the
maintainer's accepted version/commit pair from specification #249 — never
invented provenance. The review round (Copilot, 2026-11-27) added the last
group: unexpected verifier exits fail, compressed carriers scan, missing or
noncanonical checksums are layer outcomes not crashes, the selected schema is
hashed per-record, and --text escapes terminal controls.
"""

import gzip
import hashlib
import json
import subprocess
import sys
from pathlib import Path

from bioheaders import fhr, npp_report, selection
from bioheaders.cli import combine

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.executable).parent
SEQ = b">chr1\nACGTACGTAA\n"


def write_fhr(tmp_path, **over):
    record = json.loads((ROOT / "examples/example.fhr.json").read_text())
    record.update(over)
    path = tmp_path / "book.fhr.fasta"
    path.write_bytes(combine(fhr(**record), SEQ, "fasta"))
    return path


def _sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def _header_checksum(path):
    for line in Path(path).read_text().splitlines():
        if line.startswith(";~checksum:"):
            return line.split(":", 1)[1].strip()
    raise AssertionError("no checksum line")


def test_layers_pass_and_parents_not_run(tmp_path):
    path = write_fhr(tmp_path)
    report = npp_report.build_report(path)
    assert report["layers"]["schema"]["outcome"] == "valid"
    assert report["layers"]["integrity"]["outcome"] == "pass"
    assert report["layers"]["parent_links"]["outcome"] == npp_report.NOT_RUN
    assert report["outcome"] == "pass-unchecked-parents"
    assert report["input"]["stable_during_report"] is True
    assert report["certification"].startswith("None implied")


def test_integrity_bound_to_exact_physical_bytes(tmp_path):
    path = write_fhr(tmp_path)
    report = npp_report.build_report(path)
    assert report["input"]["sha256_physical"] == _sha(path)
    assert report["input"]["bytes"] == path.stat().st_size
    assert (
        report["layers"]["integrity"]["recorded_checksum"]
        == report["layers"]["integrity"]["recomputed_sha512_256"]
    )


def test_tampering_fails_integrity_only(tmp_path):
    path = write_fhr(tmp_path)
    good = path.read_bytes()
    path.write_bytes(good.replace(b"ACGTACGTAA", b"ACGTACGTAU"))
    report = npp_report.build_report(path)
    assert report["layers"]["schema"]["outcome"] == "valid"  # header untouched
    assert report["layers"]["integrity"]["outcome"] == "fail"
    assert report["outcome"] == "fail"
    assert npp_report.outcome_exit_code(report) == 1


def test_unsupported_schema_is_refused_not_certified(tmp_path):
    # A contract URL the bundled selection cannot serve must surface as its own
    # outcome; the report never validates against a guessed schema. The file is
    # built valid, then the schema line is rewritten to the unsupportable tag —
    # which also breaks the header checksum, demonstrating that the two layers
    # are decided independently.
    path = write_fhr(tmp_path)
    raw = path.read_text()
    before = [line for line in raw.splitlines() if line.startswith(";~schema:")]
    assert before, "fixture header must carry a schema line"
    raw = raw.replace(
        before[0], ";~schema: https://w3id.org/fair-bioheaders/fhr/v9.9.9", 1
    )
    path.write_text(raw)
    report = npp_report.build_report(path)
    assert report["layers"]["schema"]["outcome"] == "refused-unsupported-schema"
    assert report["layers"]["integrity"]["outcome"] == "fail"
    assert report["outcome"] == "fail"
    assert "unsupported schema version" in report["layers"]["schema"]["detail"].lower()
    assert report["schema_provenance"]["resolved"] is None


def test_parent_mismatch_maps_to_documented_exit_3(tmp_path):
    parent = ROOT / "examples/fhgff3/genome.fhr.fasta"
    record = json.loads((ROOT / "examples/fhp/rich-microdata.fhp.json").read_text())
    record["schema"] = "https://w3id.org/fair-bioheaders/fhp/v0.8.0"
    wrong = list(_header_checksum(parent))
    wrong[0] = "B" if wrong[0] != "B" else "C"
    record["derivedFrom"] = [
        {
            "headerType": "FHR",
            "relationship": "translatedFrom",
            "checksum": "".join(wrong),
        }
    ]
    path = tmp_path / "prot.fhp.fasta"
    path.write_bytes(combine(fhr(**record), b">NP_001\nMKVLAAAA\n", "fasta"))
    report = npp_report.build_report(path, parents=[parent], require_all=True)
    links = report["layers"]["parent_links"]
    assert links["verify_links_contract"]["exit_code"] == 3
    assert links["outcome"] == "mismatch-or-unchecked"
    assert any(row["state"] == "not-matched" for row in links["links"])
    assert report["outcome"] == "fail"


def test_matched_parent_passes(tmp_path):
    parent = write_fhr(tmp_path)
    record = json.loads((ROOT / "examples/fhp/rich-microdata.fhp.json").read_text())
    record["schema"] = "https://w3id.org/fair-bioheaders/fhp/v0.8.0"
    record["derivedFrom"] = [
        {
            "headerType": "FHR",
            "relationship": "translatedFrom",
            "checksum": _header_checksum(parent),
        }
    ]
    child = tmp_path / "child.fhp.fasta"
    child.write_bytes(combine(fhr(**record), b">NP_002\nMKT\n", "fasta"))
    report = npp_report.build_report(child, parents=[parent])
    assert report["layers"]["parent_links"]["outcome"] == "pass"
    assert report["outcome"] == "pass"


def test_unexpected_verifier_exit_fails_the_report(tmp_path, monkeypatch):
    # A signal-killed verify-links (negative return code) is not a completion:
    # anything outside the accepted {0} outcome must fail overall (review #2).
    path = write_fhr(tmp_path)

    class Dead:
        returncode = -9
        stdout = ""
        stderr = "killed"

    monkeypatch.setattr(npp_report.subprocess, "run", lambda *a, **k: Dead())
    report = npp_report.build_report(path, parents=[path])
    # the in-process classifier says "no recorded parents" while the child
    # "exited" -9: the cross-check must fail closed, naming the disagreement
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "error-exit--9"  # out-of-contract exit never passes
    assert "-9" not in ("", str(layer["outcome"]))
    assert report["outcome"] == "fail"
    assert npp_report.outcome_exit_code(report) == 1


def test_revision_change_during_report_fails(tmp_path, monkeypatch):
    # If the bytes move between the bound digest and the final re-check, the
    # report must say so and fail - a digest may never certify another revision
    # than the one the parent verifier read (review #1).
    path = write_fhr(tmp_path)
    original = npp_report.subprocess.run

    def mutate_then_run(*args, **kwargs):
        path.write_bytes(path.read_bytes().replace(b"ACGTACGTAA", b"TTTTTTTTTT"))
        return original(*args, **kwargs)

    monkeypatch.setattr(npp_report.subprocess, "run", mutate_then_run)
    report = npp_report.build_report(path, parents=[path])
    assert report["input"]["stable_during_report"] is False
    assert report["failure"] == "input-changed-or-unprovable-during-report"
    assert report["outcome"] == "fail"


def test_compressed_carrier_scans_and_binds_physical_bytes(tmp_path):
    # review #4: .gz must scan through the magic-aware reader like verify does,
    # while the bound sha256 stays the physical compressed bytes, explicitly.
    plain = write_fhr(tmp_path)
    gz_path = tmp_path / "book.fhr.fasta.gz"
    gz_path.write_bytes(gzip.compress(plain.read_bytes()))
    report = npp_report.build_report(gz_path)
    assert report["carrier"] == "fasta"
    assert report["layers"]["schema"]["outcome"] == "valid"
    assert report["layers"]["integrity"]["outcome"] == "pass"
    assert report["input"]["sha256_physical"] == _sha(gz_path)
    assert report["input"]["sha256_physical"] != _sha(plain)


def test_missing_checksum_is_an_absent_outcome_not_a_crash(tmp_path):
    # review #5: no checksum line => integrity reports absent; schema layer
    # still renders its own independent verdict; no AttributeError anywhere.
    path = write_fhr(tmp_path)
    kept = [
        line
        for line in path.read_text().splitlines(keepends=True)
        if not line.startswith(";~checksum:")
    ]
    path.write_text("".join(kept))
    report = npp_report.build_report(path)
    assert report["layers"]["integrity"]["outcome"] == "absent"
    assert report["layers"]["schema"]["outcome"] in ("valid", "invalid")
    assert report["outcome"] == "fail"


def test_provenance_hashes_the_selected_schema_not_the_registry(tmp_path):
    # review #6: citation, registry digest and selected-schema digest are three
    # separate facts; the resolved entry comes from record-aware selection.
    path = write_fhr(tmp_path)
    report = npp_report.build_report(path)
    prov = report["schema_provenance"]
    citation = prov["cited_contract"]
    kind, ref, filename = selection._file(citation)
    raw = selection.files(selection.__package__).joinpath(filename).read_bytes()
    assert prov["resolved"]["selected_schema_sha256"] == hashlib.sha256(raw).hexdigest()
    assert prov["resolved"]["header_type"] == kind
    assert prov["bundled_registry_sha256"] != prov["resolved"]["selected_schema_sha256"]


def test_report_is_deterministic(tmp_path):
    path = write_fhr(tmp_path)
    a = json.dumps(npp_report.build_report(path), sort_keys=True)
    b = json.dumps(npp_report.build_report(path), sort_keys=True)
    assert a == b  # no clocks, no temp paths, no live services


def test_profile_constants_are_the_accepted_pair():
    # The pairing is the maintainer's dated acceptance (specification #249);
    # changing either value without a new acceptance is a defect, not a bump.
    assert npp_report.PROFILE_NAME == "npp-fhr-publication"
    assert npp_report.PROFILE_VERSION == "0.1.0-draft.2"
    # exact accepted pair from the specification #249 decision record, not a length
    assert npp_report.PROFILE_COMMIT == "efa67d71fecb90a7b47e47f6c036324d2f71d19b"
    assert "#issuecomment-" in npp_report.PROFILE_DECISION


def test_cli_json_contract(tmp_path):
    path = write_fhr(tmp_path)
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(path)], capture_output=True, text=True
    )
    assert done.returncode == 0, done.stderr
    report = json.loads(done.stdout)  # stdout stays pure JSON
    assert report["profile"]["profile_version"] == npp_report.PROFILE_VERSION
    assert report["tool"]["name"] == "fair-bioheaders"
    assert "jats_projection" in report["not_run"]


def test_cli_text_and_missing_input(tmp_path):
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(tmp_path / "nope.fasta"), "--text"],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1
    assert "not a readable file" in done.stderr


def test_text_output_escapes_terminal_controls(tmp_path):
    # review #7: a crafted filename must not reach a terminal raw through
    # --text; the escaped rendering never contains the ESC byte.
    evil = tmp_path / "esc\x1b[2Jbook.fhr.fasta"
    record = json.loads((ROOT / "examples/example.fhr.json").read_text())
    evil.write_bytes(combine(fhr(**record), SEQ, "fasta"))
    report = npp_report.build_report(evil)
    text = npp_report.render_text(report)
    assert "\x1b" not in text
    assert "esc" in text  # the name still appears, neutralized


# --- review-hardening cases (post-merge review of 574a81ddf, gpt-6.2-sol)


def test_option_shaped_parent_never_reaches_a_child(tmp_path):
    # finding 2: '--parent=--help' must not spawn a child that prints help and
    # exits 0; the candidate is rejected in-process and the layer says so.
    path = write_fhr(tmp_path)
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(path), "--parent=--help"],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1  # option-shaped parent fails the parent layer
    report = json.loads(done.stdout)
    layer = report["layers"]["parent_links"]
    assert any(
        c["usable"] is False and "option-shaped" in (c["reason"] or "")
        for c in layer["candidates"]
    )
    assert layer["outcome"] in ("input-error", "not-classifiable") or layer.get(
        "child_skipped"
    )
    assert layer["outcome"] != "pass"


def test_inode_swap_is_detected(tmp_path):
    # finding 1: replace the PATH with a different inode (rename dance) during
    # the parent step; the descriptor still holds revision A, the path now
    # resolves elsewhere -> stability false, overall fail, report retained.
    path = write_fhr(tmp_path)
    other = tmp_path / "other.fhr.fasta"
    other.write_bytes(
        (tmp_path / "book.fhr.fasta").read_bytes().replace(b"ACGTACGTAA", b"GGGGGGGGGG")
    )
    original = npp_report.subprocess.run

    def swap_run(*args, **kwargs):
        import os

        os.replace(str(other), str(path))
        return original(*args, **kwargs)

    saved = npp_report.subprocess.run
    npp_report.subprocess.run = swap_run
    try:
        report = npp_report.build_report(path, parents=[other])
    finally:
        npp_report.subprocess.run = saved
    assert report["input"]["stable_during_report"] is False
    assert report["outcome"] == "fail"
    assert report["input"]["capture"].get("same_object_at_end") is False


def test_unchecked_parents_are_never_a_plain_pass(tmp_path):
    # finding 3: a recorded link whose type has NO usable candidate, tolerated
    # via --no-require-all, must be named 'pass-with-unchecked...', never 'pass'.
    child = write_fhr(tmp_path)
    record = json.loads((ROOT / "examples/fhp/rich-microdata.fhp.json").read_text())
    record["schema"] = "https://w3id.org/fair-bioheaders/fhp/v0.8.0"
    record["derivedFrom"] = [
        {
            "headerType": "FHR",
            "relationship": "translatedFrom",
            "checksum": _header_checksum(child),
        }
    ]
    child_file = tmp_path / "kid.fhp.fasta"
    child_file.write_bytes(combine(fhr(**record), b">NP_9\nMKT\n", "fasta"))
    useless = tmp_path / "junk.txt"
    useless.write_text("not a carrier")
    report = npp_report.build_report(child_file, parents=[useless], require_all=False)
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "pass-with-unchecked"
    assert any(row["state"] == "unchecked" for row in layer["links"])
    assert report["outcome"] == "pass-with-unchecked-links"
    assert report["outcome"] != "pass"


def test_fhr1_record_provenance_matches_the_validated_schema(tmp_path):
    # finding 4: FHR 1 rule-V6 records validate against the v0.3.1 fhr-1
    # artifact; provenance must name and hash THAT file, not the citation path.
    from importlib.resources import files as _files

    rec = {
        "schema": "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json",
        "schemaVersion": 1,
        "genome": "Legacy One",
        "version": "1",
        "taxon": {
            "name": "Drosophila busckii",
            "uri": "https://identifiers.org/taxonomy:30019",
        },
        "dateCreated": "2020-01-01",
        "metadataAuthor": [{"name": "Legacy Curator"}],
        "assemblyAuthor": [{"name": "Legacy Lab"}],
        "masking": "not-masked",
    }
    path = tmp_path / "legacy.fhr.fasta"
    body = b">chr1\nACGT\n"
    draft = combine(fhr(**rec), body, "fasta")
    path.write_bytes(draft)
    report = npp_report.build_report(path)
    resolved = report["schema_provenance"]["resolved"]
    assert resolved["release"] == "v0.3.1"
    assert resolved["schema_file"] == "schemas/fhr-1.json"
    expected = hashlib.sha256(
        _files("bioheaders").joinpath("schemas/fhr-1.json").read_bytes()
    ).hexdigest()
    assert resolved["selected_schema_sha256"] == expected


def test_error_diagnostics_escape_controls(tmp_path):
    # finding 6: an ESC-laden missing path must not emit raw terminal controls
    evil = str(tmp_path / "bad\x1b[2Jname.fasta").replace("\x1b", "\x1b")
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", evil], capture_output=True, text=True
    )
    assert done.returncode == 1
    assert "\x1b" not in done.stderr


def test_determinism_across_processes(tmp_path):
    # finding 7: the honest claim - fixed inputs, paths, candidates and
    # environment render byte-identical reports across separate processes
    path = write_fhr(tmp_path)
    outs = []
    for _ in range(2):
        done = subprocess.run(
            [str(BIN / "bioheaders"), "npp", str(path)],
            capture_output=True,
            text=True,
        )
        outs.append(done.stdout)
    assert (
        outs[0] == outs[1]
        and json.loads(outs[0])["outcome"] == "pass-unchecked-parents"
    )


def test_genome_reference_unchecked_is_explicit(tmp_path):
    record = json.loads(
        (ROOT / "examples/fhgff3/minimal-reference.microdata.fhgff3.json").read_text()
    )
    child = tmp_path / "annotation.gff3"
    child.write_bytes(combine(fhr(**record), b"##gff-version 3\n", "gff3"))
    unrelated = tmp_path / "unrelated.txt"
    unrelated.write_text("not a genome")
    for require_all, expected in [
        (False, "pass-with-unchecked"),
        (True, "mismatch-or-unchecked"),
    ]:
        report = npp_report.build_report(
            child, parents=[unrelated], require_all=require_all
        )
        layer = report["layers"]["parent_links"]
        assert layer["links"][0]["state"] == "unchecked"
        assert layer["outcome"] == expected
        assert report["outcome"] == (
            "fail" if require_all else "pass-with-unchecked-links"
        )


def test_scan_uses_hashed_capture_during_in_place_aba(tmp_path, monkeypatch):
    import bioheaders.cli as cli

    path = write_fhr(tmp_path)
    original_bytes = path.read_bytes()
    other_record = json.loads((ROOT / "examples/example.fhr.json").read_text())
    other = combine(fhr(**other_record), b">chr1\nTTTTTTTTTT\n", "fasta")
    original_scan = cli.SequenceScan

    def scan_while_source_is_other(chunks, kind):
        path.write_bytes(other)
        try:
            return original_scan(chunks, kind)
        finally:
            path.write_bytes(original_bytes)

    monkeypatch.setattr(cli, "SequenceScan", scan_while_source_is_other)
    report = npp_report.build_report(path)
    assert (
        report["input"]["sha256_physical"] == hashlib.sha256(original_bytes).hexdigest()
    )
    assert report["layers"]["integrity"]["recomputed_sha512_256"] == _header_checksum(
        path
    )
    assert report["input"]["stable_during_report"] is False
    assert report["outcome"] == "fail"


def test_initial_path_stat_failure_retains_capture(tmp_path, monkeypatch):
    import os

    path = write_fhr(tmp_path)
    real_stat = os.stat

    def missing_after_open(name, *args, **kwargs):
        if str(name) == str(path) and isinstance(name, str):
            raise FileNotFoundError("renamed after capture")
        return real_stat(name, *args, **kwargs)

    monkeypatch.setattr(npp_report.os, "stat", missing_after_open)
    report = npp_report.build_report(path)
    assert report["layers"]["schema"]["outcome"] == "valid"
    assert report["layers"]["integrity"]["outcome"] == "pass"
    assert report["input"]["capture"]["same_object_at_start"] is False
    assert "FileNotFoundError" in report["input"]["capture"]["start_check_failed"]
    assert report["outcome"] == "fail"


def test_initial_identity_mismatch_fails_even_when_end_matches(tmp_path, monkeypatch):
    import os

    path = write_fhr(tmp_path)
    other = tmp_path / "other.fasta"
    other.write_bytes(path.read_bytes())
    other_stat = other.stat()
    real_stat = os.stat
    changed = False

    def initial_mismatch(name, *args, **kwargs):
        nonlocal changed
        if str(name) == str(path) and isinstance(name, str) and not changed:
            changed = True
            return other_stat
        return real_stat(name, *args, **kwargs)

    monkeypatch.setattr(npp_report.os, "stat", initial_mismatch)
    report = npp_report.build_report(path)
    assert report["input"]["capture"]["same_object_at_start"] is False
    assert report["input"]["capture"]["same_object_at_end"] is True
    assert report["outcome"] == "fail"


def test_launch_failure_retains_layers_and_closing_checks(tmp_path, monkeypatch):
    path = write_fhr(tmp_path)

    def cannot_launch(*args, **kwargs):
        path.write_bytes(path.read_bytes().replace(b"ACGTACGTAA", b"TTTTTTTTTT"))
        raise OSError("process resources unavailable")

    monkeypatch.setattr(npp_report.subprocess, "run", cannot_launch)
    report = npp_report.build_report(path, parents=[path])
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "launch-error"
    assert layer["verify_links_contract"]["exit_code"] is None
    assert (
        "process resources unavailable"
        in layer["verify_links_contract"]["launch_error"]
    )
    assert report["layers"]["schema"]["outcome"] == "valid"
    assert report["layers"]["integrity"]["outcome"] == "pass"
    assert report["input"]["stable_during_report"] is False
    assert report["outcome"] == "fail"


# --- review #222 contract-fidelity cases (gpt-6.2-sol, 2026-11-28)


def test_checksum_match_across_types_agrees_with_child(tmp_path):
    # shared match rule: verify-links matches candidates BY CHECKSUM first;
    # the classifier must not invent a stricter type gate (that produced
    # conflicting per-link readings with agreeing exits before the fix)
    genome = ROOT / "examples/fhgff3/genome.fhr.fasta"
    gsum = _header_checksum(genome)
    record = json.loads((ROOT / "examples/fhp/rich-microdata.fhp.json").read_text())
    record["schema"] = "https://w3id.org/fair-bioheaders/fhp/v0.8.0"
    record["derivedFrom"] = [
        {"headerType": "FHP", "relationship": "translatedFrom", "checksum": gsum}
    ]  # deliberately mislabelled type; checksum of the REAL candidate file
    path = tmp_path / "cross.fhp.fasta"
    path.write_bytes(combine(fhr(**record), b">NP_X\nMKT\n", "fasta"))
    report = npp_report.build_report(path, parents=[genome])
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "pass"
    assert layer["verify_links_contract"]["exit_code"] == 0
    assert layer["links"][0]["state"] == "matched"


def test_missing_candidate_is_input_error_not_disagreement(tmp_path):
    # the child's documented exit 1 (an input it could not read) must be
    # PRESERVED as input-error even when the classifier tolerated the gap;
    # previously the precedence produced classifier-disagreement
    path = write_fhr(tmp_path)
    report = npp_report.build_report(
        path, parents=[tmp_path / "gone.fasta"], require_all=False
    )
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "input-error"
    assert layer["verify_links_contract"]["exit_code"] == 1


def test_cli_error_diagnostics_cannot_forge_lines(tmp_path):
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(tmp_path / "a\nb.fasta")],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1
    assert done.stderr.count("\n") == 1
    assert "\x1b" not in done.stderr


def test_fifo_candidate_cannot_hang_the_report(tmp_path):
    # review #222 blocker: a FIFO candidate must produce a structured
    # input-error with a BOUNDED runtime - never an open() that waits forever
    import os
    import time

    path = write_fhr(tmp_path)
    fifo = tmp_path / "pipe.fasta"
    os.mkfifo(fifo)
    start = time.monotonic()
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(path), "--parent", str(fifo)],
        capture_output=True,
        text=True,
        timeout=20,
    )
    elapsed = time.monotonic() - start
    assert elapsed < 15, f"report blocked for {elapsed:.1f}s"
    report = json.loads(done.stdout)
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "input-error"
    assert "non-regular" in layer["child_skipped"]
    assert done.returncode == 1


def test_input_fifo_swap_is_rejected_without_blocking(tmp_path, monkeypatch):
    import os

    import pytest

    path = write_fhr(tmp_path)
    real_open = os.open

    def swap_before_open(name, flags, *args, **kwargs):
        if str(name) == str(path):
            assert flags & os.O_NONBLOCK
            path.unlink()
            os.mkfifo(path)
        return real_open(name, flags, *args, **kwargs)

    monkeypatch.setattr(npp_report.os, "open", swap_before_open)
    with pytest.raises(ValueError, match="not a regular file"):
        npp_report.build_report(path)


def test_unknown_genome_reference_status_fails_closed(tmp_path, monkeypatch):
    import bioheaders.cli as cli

    child = write_fhr(tmp_path)
    monkeypatch.setattr(
        cli, "genome_reference_result", lambda *a: ("new-state", "unknown", [])
    )
    data = fhr(genomeReference={"seqcol_id": "synthetic"})
    rows, _ = npp_report._classify_links(data, [child])
    assert rows[0]["state"] == "not-classifiable"


def test_unknown_pass_like_outcome_never_gets_exit_zero():
    assert npp_report.outcome_exit_code({"outcome": "pass-but-unverified"}) == 1
    for outcome in ("pass", "pass-unchecked-parents", "pass-with-unchecked-links"):
        assert npp_report.outcome_exit_code({"outcome": outcome}) == 0


# --- review #222 second-round findings (gpt-6.2-sol at 900c541)


def test_child_timeout_is_named_and_layers_retained(tmp_path, monkeypatch):
    import subprocess as _sp

    path = write_fhr(tmp_path)

    def timeout(*a, **k):
        raise _sp.TimeoutExpired("verify-links", 1)

    monkeypatch.setattr(npp_report.subprocess, "run", timeout)
    # a RECORDED link forces the child to be invoked (no-links runs skip it)
    record = json.loads((ROOT / "examples/fhp/rich-microdata.fhp.json").read_text())
    record["schema"] = "https://w3id.org/fair-bioheaders/fhp/v0.8.0"
    record["derivedFrom"] = [
        {
            "headerType": "FHR",
            "relationship": "translatedFrom",
            "checksum": _header_checksum(path),
        }
    ]
    kid = tmp_path / "k.fhp.fasta"
    kid.write_bytes(combine(fhr(**record), b">NP_T\nMKT\n", "fasta"))
    report = npp_report.build_report(kid, parents=[path])
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "verifier-timeout"
    assert (
        layer["verify_links_contract"]["timeout_seconds"]
        == npp_report.VERIFY_LINKS_TIMEOUT_SECONDS
    )
    assert report["layers"]["schema"]["outcome"] == "valid"  # retained
    assert report["layers"]["integrity"]["outcome"] == "pass"  # retained
    assert report["outcome"] == "fail"
    assert npp_report.outcome_exit_code(report) == 1


def test_unprovable_initial_identity_never_hands_path_to_child(tmp_path, monkeypatch):
    # review #222 HIGH: if the path already fails the descriptor-identity check,
    # launching verify-links on the live path could block on a substituted FIFO
    path = write_fhr(tmp_path)
    decoy = tmp_path / "decoy.fhr.fasta"
    decoy.write_bytes(path.read_bytes())
    calls = []
    real_run = npp_report.subprocess.run

    def spy(*a, **k):
        calls.append(a)
        return real_run(*a, **k)

    monkeypatch.setattr(npp_report.subprocess, "run", spy)
    real_stat = npp_report.os.stat
    import os as _os

    def swapped_stat(target, *a, **k):
        if str(target) == str(path):
            return _os.stat(decoy)
        return real_stat(target, *a, **k)

    monkeypatch.setattr(npp_report.os, "stat", swapped_stat)
    report = npp_report.build_report(path, parents=[decoy])
    layer = report["layers"]["parent_links"]
    assert layer["outcome"] == "input-error"
    assert "identity" in layer["child_skipped"]
    assert not any("verify-links" in " ".join(map(str, c)) for c in calls)
    assert report["outcome"] == "fail"


def test_malformed_candidate_metadata_is_structured_not_fatal(tmp_path):
    # review #222 Medium: comparator must not explode on integer accessionID in
    # a CANDIDATE's metadata; the row becomes candidate-error and everything
    # else survives
    from bioheaders import fhr as fhr_factory

    # build a fully valid candidate, then inject an accessionID SCALAR line:
    # combine() would refuse to generate this (schema), but a submitted file
    # can contain it, and _parent's own checksum recomputation keeps the
    # candidate usable - exactly the review's reproduction shape
    cand_rec = json.loads((ROOT / "examples/minimal.fhr.json").read_text())
    good = combine(fhr_factory(**cand_rec), b">chr9\nACGT\n", "fasta").decode()
    lines = good.splitlines(keepends=True)
    for i, ln in enumerate(lines):
        if ln.startswith(";~schema:"):
            lines.insert(i + 1, ";~accessionID: 5\n")
            lines.insert(i + 2, ";~seqcol_id: AbCdEfGhIjKlMnOpQrStUv\n")
            break
    cand = tmp_path / "cand.fhr.fasta"
    cand.write_text("".join(lines), encoding="utf-8")

    d = fhr_factory()
    d.__dict__["genomeReference"] = {
        "accession": "GCF_000000001.1",
        "seqcol_id": "x" * 22,
    }
    rows, cands = npp_report._classify_links(d, [cand])
    assert cands[0]["usable"] is True, cands[0]
    assert rows[-1]["link"] == "genomeReference"
    # the reference has a seqcol to compare and the candidate now carries a
    # seqcol STRING plus an accessionID INT -> the comparator walks into the
    # int accessionID and would crash unguarded
    assert rows[-1]["state"] == "candidate-error", rows
