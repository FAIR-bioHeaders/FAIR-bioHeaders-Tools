# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
import json
import os
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest

from bioheaders import cli, npp_report

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.executable).parent


def test_html_preview_converts_verified_snapshot(tmp_path, monkeypatch):
    source = ROOT / "examples/fhgff3/genome.fhr.fasta"
    src = tmp_path / "input.fasta"
    original = source.read_bytes()
    src.write_bytes(original)
    out = tmp_path / "preview.html"
    report = npp_report.build_report(src)
    run = subprocess.run

    def replace_input_then_convert(command, **kwargs):
        snapshot = Path(command[-2])
        assert snapshot.read_bytes() == original
        src.write_bytes(b"replaced after verification")
        return run(command, **kwargs)

    monkeypatch.setattr(subprocess, "run", replace_input_then_convert)
    cli._npp_html_preview(SimpleNamespace(input=str(src), html_out=str(out)), report)

    assert report["layers"]["html_preview"]["outcome"] == "pass"
    assert out.read_text().lstrip().startswith("<div itemscope")
    assert src.read_bytes() != original


def test_html_preview_passes_for_valid_fhr(tmp_path):
    src = ROOT / "examples/fhgff3/genome.fhr.fasta"
    out = tmp_path / "preview.html"
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(src), "--html-out", str(out)],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 0, done.stderr
    report = json.loads(done.stdout)
    html = report["layers"]["html_preview"]
    assert html["outcome"] == "pass" and out.read_text().lstrip().startswith(
        "<div itemscope"
    )
    assert "rendering preview" in html["disclaimer"]
    # independence: verification layers unchanged by the preview
    assert report["layers"]["schema"]["outcome"] == "valid"
    assert report["layers"]["integrity"]["outcome"] == "pass"


def test_html_preview_format_does_not_depend_on_output_suffix(tmp_path):
    src = ROOT / "examples/fhgff3/genome.fhr.fasta"
    out = tmp_path / "preview.json"
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(src), "--html-out", str(out)],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 0, done.stderr
    assert json.loads(done.stdout)["layers"]["html_preview"]["outcome"] == "pass"
    assert out.read_text().lstrip().startswith("<div itemscope")


def test_html_preview_rejects_stdout(tmp_path):
    src = ROOT / "examples/fhgff3/genome.fhr.fasta"
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(src), "--html-out", "-"],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1
    report = json.loads(done.stdout)
    assert report["layers"]["html_preview"]["outcome"] == "blocked"
    assert "not stdout" in report["layers"]["html_preview"]["reason"]
    assert "<div itemscope" not in done.stdout


def test_html_preview_rejects_input_and_jats_collisions(tmp_path):
    src = tmp_path / "input.fasta"
    original = (ROOT / "examples/fhgff3/genome.fhr.fasta").read_bytes()
    src.write_bytes(original)
    alias = tmp_path / "input-hardlink.fasta"
    os.link(src, alias)
    symlink = tmp_path / "input-symlink.fasta"
    symlink.symlink_to(src)
    for output in (alias, symlink):
        same_input = subprocess.run(
            [str(BIN / "bioheaders"), "npp", str(src), "--html-out", str(output)],
            capture_output=True,
            text=True,
        )
        assert same_input.returncode == 2
    assert src.read_bytes() == original

    jats_out = tmp_path / "shared.html"
    same_jats = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(src),
            "--context",
            str(ROOT / "tests/data/npp/context.yaml"),
            "--jats-out",
            str(jats_out),
            "--html-out",
            str(jats_out),
        ],
        capture_output=True,
        text=True,
    )
    assert same_jats.returncode == 2
    assert not jats_out.exists()


def test_html_preview_blocked_for_invalid_schema(tmp_path):
    src = ROOT / "examples/fhgff3/header-invalid.fhgff3.gff3"
    out = tmp_path / "p.html"
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(src), "--html-out", str(out)],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1
    report = json.loads(done.stdout)
    assert report["layers"]["html_preview"]["outcome"] == "blocked"
    assert not out.exists()


def test_html_preview_is_reported_in_text_mode(tmp_path):
    src = ROOT / "examples/fhgff3/genome.fhr.fasta"
    out = tmp_path / "preview.html"
    done = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(src),
            "--html-out",
            str(out),
            "--text",
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 0, done.stderr
    assert "HTML preview: pass" in done.stdout
    assert f"HTML preview artifact: {out}" in done.stdout
    assert "HTML preview scope: rendering preview" in done.stdout


def test_html_preview_failure_is_reported_in_text_mode(tmp_path):
    src = ROOT / "examples/fhgff3/genome.fhr.fasta"
    done = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(src),
            "--html-out",
            str(tmp_path),
            "--text",
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1
    assert "HTML preview: fail" in done.stdout
    assert "HTML preview reason: " in done.stdout
    assert "Is a directory" in done.stdout


def test_html_preview_text_escapes_reason_controls(tmp_path):
    report = npp_report.build_report(ROOT / "examples/fhgff3/genome.fhr.fasta")
    report["layers"]["html_preview"] = {
        "outcome": "fail",
        "reason": "bad\x1b[2Jpreview\nforged line",
    }

    rendered = npp_report.render_text(report)

    assert "HTML preview: fail" in rendered
    assert "\x1b" not in rendered
    assert "\nforged line" not in rendered


def _case_insensitive(dir):
    probe = Path(dir) / "CASEProbe.txt"
    probe.write_text("x")
    alias = Path(dir) / "caseprobe.txt"
    hit = alias.exists()
    probe.unlink()
    return hit


def test_new_destination_case_alias_collision_rejected(tmp_path):
    if not _case_insensitive(tmp_path):
        pytest.skip("requires a case-insensitive filesystem (APFS/NTFS behaviour)")
    src = ROOT / "examples/fhgff3/genome.fhr.fasta"
    ctx = ROOT / "tests/data/npp/context.yaml"
    html = tmp_path / "Preview.xml"
    jats = tmp_path / "preview.xml"
    done = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(src),
            "--html-out",
            str(html),
            "--context",
            str(ctx),
            "--jats-out",
            str(jats),
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 2
    assert "html-out" in done.stderr or "jats-out" in done.stderr
    assert not html.exists() and not jats.exists()


def test_devnull_destination_is_not_a_passing_artifact(tmp_path):
    src = ROOT / "examples/fhgff3/genome.fhr.fasta"
    done = subprocess.run(
        [str(BIN / "bioheaders"), "npp", str(src), "--html-out", "/dev/null"],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1
    report = json.loads(done.stdout)
    html = report["layers"]["html_preview"]
    assert html["outcome"] == "fail"
    assert "regular file" in html.get("reason", "") or "artifact_sha256" not in html
