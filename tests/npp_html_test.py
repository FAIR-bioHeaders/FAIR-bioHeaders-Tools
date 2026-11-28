# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.executable).parent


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
