# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""JATS projection parity and guard tests (FAIR-bioHeaders-Tools#169, PR-B).

The golden vector is the MAINTAINER-ACCEPTED fixture byte-for-byte: rendering
the accepted source under the harness's exact binding comment must reproduce
the accepted ``output-jats.xml`` with the four documented L-statistic unit fixes, and the production binding
banner may differ ONLY on that one line. Surface parity (journal vs preprint
context over the same bytes) is the #292 2026-11-21 rule. Guard cases reuse the
accepted failure fixtures; a blocked projection is never silently rewritten
into a passing one, and schema/integrity outcomes stay independent of the
projection layer.
"""

import hashlib
import json
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

import pytest
import yaml

from bioheaders import npp_jats

ROOT = Path(__file__).resolve().parents[1]
FIX = ROOT / "tests" / "data" / "npp"
BIN = Path(sys.executable).parent


def source():
    return json.loads((FIX / "source.fhr.json").read_text())


def context(name="context.yaml"):
    return yaml.safe_load((FIX / name).read_text())


def fasta_digest(data: bytes) -> str:
    """R2-R4 FASTA header checksum exactly as the accepted harness computes it."""
    import base64

    kept = b"".join(
        line
        for line in data.splitlines(keepends=True)
        if not line.startswith(b";~checksum:")
    )
    return base64.b64encode(hashlib.new("sha512_256", kept).digest()).decode("ascii")


def golden_lines():
    return (FIX / "output-jats.xml").read_text(encoding="utf-8").splitlines()


def harness_comment():
    return golden_lines()[1]


def golden_fragment():
    # Preserve the digest-pinned historical fixture. Its four L-statistic rows
    # incorrectly label counts as bp; compare with that exact, scoped correction
    # until the owning specification adopts a corrected fixture revision.
    text = (FIX / "output-jats.xml").read_text(encoding="utf-8")
    for field in ("L50", "L90", "scaffoldL50", "scaffoldL90"):
        value = source()["vitalStats"][field]
        before = f"<th>vitalStats.{field}</th><td>{value} (bp)</td>"
        assert text.count(before) == 1
        text = text.replace(before, f"<th>vitalStats.{field}</th><td>{value}</td>")
    return text


def test_golden_byte_identity_under_harness_binding():
    provenance = json.loads(
        (ROOT / "bioheaders" / "npp_profile" / "provenance.json").read_text(
            encoding="utf-8"
        )
    )
    for filename, pin in provenance["files"].items():
        actual = hashlib.sha256((ROOT / filename).read_bytes()).hexdigest()
        assert actual == pin["sha256"], filename
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    out = npp_jats.build_fragment(
        source(),
        digest,
        table_id="fh-metadata-synthetic-example",
        binding_comment=harness_comment(),
    )
    assert out == golden_fragment()


def test_production_banner_differs_only_on_the_binding_line():
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    ours = npp_jats.build_fragment(
        source(), digest, table_id="fh-metadata-synthetic-example"
    ).splitlines()
    golden = golden_fragment().splitlines()
    assert len(ours) == len(golden)
    diffs = [i for i, (a, b) in enumerate(zip(ours, golden)) if a != b]
    assert diffs == [1]  # only the generator identity line
    assert "emitter=bioheaders.npp_jats" in ours[1]


def test_surface_parity_journal_vs_preprint_context():
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    a = npp_jats.build_fragment(source(), digest)
    b = npp_jats.build_fragment(
        source(), digest
    )  # table inputs are surface-free by design
    assert a == b
    # and via project(): both contexts must render the identical fragment
    fa, ia = npp_jats.project(source(), context(), digest)
    fb, ib = npp_jats.project(
        source(), context("preprint/context-preprint.yaml"), digest
    )
    assert ia == ib == [] and fa == fb


def test_fragment_parses_as_xml():
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    frag = npp_jats.build_fragment(source(), digest)
    ET.fromstring(frag)  # well-formedness only: NOT a JATS schema validation


def test_unknown_path_refuses_render():
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    bad = source()
    bad["notInTheAcceptedTable"] = "x"
    with pytest.raises(ValueError, match="not in the accepted mapping slice"):
        npp_jats.build_fragment(bad, digest)


def test_units_and_order_preserved():
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    frag = npp_jats.build_fragment(source(), digest)
    lines = frag.splitlines()
    stats = [ln for ln in lines if "N50" in ln and "<tr>" in ln]
    assert stats and all("(bp)" in ln for ln in stats)
    root = ET.fromstring(frag)
    rows = {
        row.findtext("th"): row.findtext("td") for row in root.findall(".//tbody/tr")
    }
    for field in ("L50", "L90", "scaffoldL50", "scaffoldL90"):
        assert rows[f"vitalStats.{field}"] == str(source()["vitalStats"][field])
    order = [
        ln.split("<th>")[1].split("</th>")[0] for ln in lines if ln.startswith("<tr>")
    ]
    assert order[:3] == [
        "schema",
        "schemaVersion",
        "genome",
    ]  # the golden pins the exact accepted order (input traversal keeps nested objects grouped)


def test_values_are_escaped_not_interpreted():
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    evil = source()
    evil["genome"] = "X<script>&drop"
    frag = npp_jats.build_fragment(evil, digest)
    ET.fromstring(frag)  # still well-formed: escaping worked
    row = [ln for ln in frag.splitlines() if "<th>genome</th>" in ln][0]
    assert "&lt;script&gt;" in row and "&amp;" in row
    # quotes: legal (unescaped, golden parity) in text; escaped in attributes
    evil2 = source()
    evil2["accessionID"] = {"name": 'A"B', "url": "https://example.org/x"}
    frag2 = npp_jats.build_fragment(evil2, digest)
    ET.fromstring(frag2)
    ro = [ln for ln in frag2.splitlines() if "document-id" in ln][0]
    assert "&quot;" in ro.split("document-id=")[1].split(">")[0]


@pytest.mark.parametrize(
    "ctx_file, needle",
    [
        ("failures/omission-agency/context.yaml", "AGENCY_UNPINNED"),
        ("failures/identity-doi-collision/context.yaml", "IDENTITY_MIXUP"),
    ],
)
def test_accepted_failure_fixtures_block_with_their_guard(ctx_file, needle):
    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    frag, issues = npp_jats.project(source(), context(ctx_file), digest)
    assert frag is None
    assert any(needle in i for i in issues)


def test_corrupted_bytes_report_checksum_mismatch():
    corrupted = (FIX / "failures/corrupted-bytes/corrupted.fhr.fasta").read_bytes()
    declared = (
        [ln for ln in corrupted.decode().splitlines() if ln.startswith(";~checksum:")][
            0
        ]
        .split(":", 1)[1]
        .strip()
    )
    actual = fasta_digest(corrupted)
    frag, issues = npp_jats.project(
        source(), context(), actual, declared_digest=declared
    )
    assert frag is None and any("CHECKSUM_MISMATCH" in i for i in issues)


def test_context_contract_violation_is_named():
    bad = context()
    bad["profileVersion"] = "0.9.9-not-the-accepted-one"
    frag, issues = npp_jats.project(source(), bad, "x")
    assert frag is None and any(i.startswith("CONTEXT_SCHEMA") for i in issues)


def test_profile_load_reports_accepted_status():
    profile, paths = npp_jats.load_profile()
    assert profile["profile_version"] == "0.1.0-draft.2"
    assert profile["official"] is False
    assert profile["status"] == "adopted"
    assert len(paths) >= 50  # one reviewed entry per FHR property path


def test_cli_projection_pass_and_separation(tmp_path):
    out = tmp_path / "frag.xml"
    done = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(FIX / "spikeset.fhr.fasta"),
            "--context",
            str(FIX / "context.yaml"),
            "--jats-out",
            str(out),
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 0, done.stderr
    report = json.loads(done.stdout)
    proj = report["layers"]["projection"]
    assert proj["outcome"] == "pass" and "not registration" in proj["disclaimer"]
    # the written artifact is exactly what the verified digest re-renders
    digest = report["layers"]["integrity"]["recomputed_sha512_256"]
    assert out.read_text() == npp_jats.build_fragment(source(), digest)
    # layers stay independent and all present in the SAME report
    assert report["layers"]["schema"]["outcome"] == "valid"
    assert report["layers"]["integrity"]["outcome"] == "pass"
    assert report["layers"]["parent_links"]["outcome"] == "not-run"
    # an executed projection replaces the PR-A not-run placeholder honestly
    assert "jats_projection" not in report["not_run"]


def test_cli_blocked_projection_keeps_other_layers_intact(tmp_path):
    out = tmp_path / "frag.xml"
    done = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(FIX / "spikeset.fhr.fasta"),
            "--context",
            str(FIX / "failures/omission-agency/context.yaml"),
            "--jats-out",
            str(out),
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 1
    report = json.loads(done.stdout)
    assert report["layers"]["schema"]["outcome"] == "valid"  # NOT rewritten
    assert report["layers"]["integrity"]["outcome"] == "pass"
    assert report["layers"]["projection"]["outcome"] == "blocked"
    assert "jats_projection" not in report["not_run"]
    assert not out.exists()  # blocked never writes a partial artifact
    assert report["outcome"] == "fail"


def test_cli_context_requires_jats_out():
    done = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(FIX / "spikeset.fhr.fasta"),
            "--context",
            str(FIX / "context.yaml"),
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == 2
    assert "--jats-out is required" in done.stderr


def test_projection_rechecks_metadata_bytes_not_the_checksum_declaration(tmp_path):
    path = tmp_path / "changed.fasta"
    original = (FIX / "spikeset.fhr.fasta").read_bytes()
    path.write_bytes(original)
    path.write_bytes(original.replace(b"spikeset", b"changed"))
    assert path.read_bytes() != original
    fragment, issues = npp_jats.project_file(path, context(), fasta_digest(original))
    assert fragment is None
    assert any("CHECKSUM_MISMATCH" in issue for issue in issues)


def test_projection_binds_compressed_physical_revision(tmp_path):
    import gzip

    logical = (FIX / "spikeset.fhr.fasta").read_bytes()
    path = tmp_path / "source.fasta.gz"
    before = gzip.compress(logical, mtime=1)
    path.write_bytes(gzip.compress(logical, mtime=2))
    fragment, issues = npp_jats.project_file(
        path,
        context(),
        fasta_digest(logical),
        expected_physical_sha256=hashlib.sha256(before).hexdigest(),
        expected_physical_bytes=len(before),
    )
    assert fragment is None
    assert any("INPUT_REVISION_MISMATCH" in issue for issue in issues)
    # Matching physical bytes still scan transparently through gzip.
    fragment, issues = npp_jats.project_file(
        path,
        context(),
        fasta_digest(logical),
        expected_physical_sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
        expected_physical_bytes=path.stat().st_size,
    )
    assert issues == [] and fragment


def test_unstable_report_blocks_projection_without_touching_layers(
    tmp_path, monkeypatch
):
    from argparse import Namespace

    from bioheaders import cli, npp_report

    report = npp_report.build_report(FIX / "spikeset.fhr.fasta")
    report["input"]["stable_during_report"] = False
    report["outcome"] = "fail"
    report["failure"] = "input-changed-during-report"
    original_layers = json.loads(json.dumps(report["layers"]))
    monkeypatch.setattr(
        npp_jats, "project_file", lambda *a, **k: pytest.fail("must not project")
    )
    cli._npp_projection(
        Namespace(context="unread.yaml", jats_out=str(tmp_path / "x.xml")), report
    )
    assert report["layers"]["projection"]["outcome"] == "blocked"
    assert "stable" in report["layers"]["projection"]["issues"][0]
    assert report["outcome"] == "fail"
    for layer, result in original_layers.items():
        assert report["layers"][layer] == result
    assert not (tmp_path / "x.xml").exists()


def test_projection_scans_the_captured_revision_even_if_original_path_changes(
    tmp_path, monkeypatch
):
    from bioheaders import cli

    path = tmp_path / "source.fasta"
    original = (FIX / "spikeset.fhr.fasta").read_bytes()
    path.write_bytes(original)
    open_input = cli.open_input

    def replace_original_before_scan(snapshot):
        assert Path(snapshot) != path
        path.write_bytes(original.replace(b"spikeset", b"changed"))
        return open_input(snapshot)

    monkeypatch.setattr(cli, "open_input", replace_original_before_scan)
    fragment, issues = npp_jats.project_file(
        path,
        context(),
        fasta_digest(original),
        expected_physical_sha256=hashlib.sha256(original).hexdigest(),
        expected_physical_bytes=len(original),
    )
    assert issues == []
    assert fragment == npp_jats.build_fragment(source(), fasta_digest(original))
    assert path.read_bytes() != original


def test_projection_removed_input_is_a_blocked_outcome(tmp_path):
    fragment, issues = npp_jats.project_file(tmp_path / "gone.fasta", context(), "old")
    assert fragment is None and issues[0].startswith("INPUT_UNREADABLE")


@pytest.mark.parametrize("blocked", [False, True])
def test_cli_text_reports_projection_outcome_and_issues(tmp_path, blocked):
    out = tmp_path / "frag.xml"
    ctx = "failures/omission-agency/context.yaml" if blocked else "context.yaml"
    done = subprocess.run(
        [
            str(BIN / "bioheaders"),
            "npp",
            str(FIX / "spikeset.fhr.fasta"),
            "--context",
            str(FIX / ctx),
            "--jats-out",
            str(out),
            "--text",
        ],
        capture_output=True,
        text=True,
    )
    assert done.returncode == int(blocked), done.stderr
    assert "schema: valid" in done.stdout and "integrity: pass" in done.stdout
    assert f"projection: {'blocked' if blocked else 'pass'}" in done.stdout
    not_run = next(
        line for line in done.stdout.splitlines() if line.startswith("not run:")
    )
    assert "jats_projection" not in not_run
    if blocked:
        assert "projection issue: AGENCY_UNPINNED" in done.stdout
    else:
        assert f"projection artifact: {out}" in done.stdout


def test_projection_text_escapes_untrusted_issues_and_artifact_paths():
    from bioheaders import npp_report

    report = npp_report.build_report(FIX / "spikeset.fhr.fasta")
    report["not_run"].pop("jats_projection")
    report["layers"]["projection"] = {
        "outcome": "blocked",
        "issues": ["bad\x1b[2Jcontext\nforged line"],
        "artifact": "bad\x1b[2Joutput.xml",
    }
    rendered = npp_report.render_text(report)
    assert "projection: blocked" in rendered
    assert "\x1b" not in rendered
    assert "\nforged line" not in rendered


@pytest.mark.parametrize("ending", ["\n", "\r", "\t", " "])
def test_whitespace_in_accession_is_text_only(ending):
    record = source()
    record["accessionID"]["url"] = "https://example.org/accession" + ending
    fragment = npp_jats.build_fragment(record, record["checksum"])
    root = ET.fromstring(fragment)
    assert root.find("related-object/ext-link") is None
    rows = {
        row.findtext("th"): row.findtext("td") for row in root.findall(".//tbody/tr")
    }
    assert rows["accessionID.url"] == record["accessionID"]["url"]


def test_xml_normalization_does_not_change_supplied_values():
    record = source()
    record["genome"] = "before\rafter"
    record["accessionID"]["name"] = "name\twith\nline\rbreaks"
    fragment = npp_jats.build_fragment(record, record["checksum"])
    root = ET.fromstring(fragment)
    rows = {
        row.findtext("th"): row.findtext("td") for row in root.findall(".//tbody/tr")
    }
    assert rows["genome"] == record["genome"]
    assert (
        root.find("related-object").get("document-id") == record["accessionID"]["name"]
    )


def test_context_size_and_yaml_structure_are_bounded(tmp_path, monkeypatch):
    from argparse import Namespace

    from bioheaders import cli, npp_report

    ctx = tmp_path / "context.yaml"
    ctx.write_bytes(b"x" * 65)
    monkeypatch.setattr(cli, "MAX_METADATA_BYTES", 64)
    report = npp_report.build_report(FIX / "spikeset.fhr.fasta")
    cli._npp_projection(
        Namespace(
            input=str(FIX / "spikeset.fhr.fasta"),
            context=str(ctx),
            jats_out=str(tmp_path / "out.xml"),
        ),
        report,
    )
    assert report["layers"]["projection"]["outcome"] == "blocked"
    assert "size limit" in report["layers"]["projection"]["issues"][0]
    assert report["layers"]["integrity"]["outcome"] == "pass"
    # Reuse the toolkit loader's node/depth, alias and duplicate-key controls.
    ctx.write_text("article: &loop\n  authors: [*loop]\n")
    report = npp_report.build_report(FIX / "spikeset.fhr.fasta")
    cli._npp_projection(
        Namespace(
            input=str(FIX / "spikeset.fhr.fasta"),
            context=str(ctx),
            jats_out=str(tmp_path / "out.xml"),
        ),
        report,
    )
    assert "anchors and aliases" in report["layers"]["projection"]["issues"][0]
    assert not (tmp_path / "out.xml").exists()


@pytest.mark.parametrize("ctx", [None, {"article": None}, {"deposit": None}])
def test_malformed_context_blocks_before_semantic_checks(ctx):
    fragment, issues = npp_jats.project(source(), ctx, source()["checksum"])
    assert fragment is None and issues
    assert all(issue.startswith("CONTEXT_SCHEMA") for issue in issues)


@pytest.mark.parametrize(
    "scheme", ["javascript:alert(1)", "data:text/html,bad", "file:///etc/passwd"]
)
def test_unsafe_accession_urls_remain_text_without_active_links(scheme):
    record = source()
    record["accessionID"]["url"] = scheme
    root = ET.fromstring(npp_jats.build_fragment(record, record["checksum"]))
    assert root.find("related-object/ext-link") is None
    assert any(row.findtext("td") == scheme for row in root.findall(".//tbody/tr"))


def test_forbidden_xml_control_blocks_instead_of_rewriting_metadata():
    record = source()
    record["genome"] = "bad\x01name"
    fragment, issues = npp_jats.project(record, context(), record["checksum"])
    assert fragment is None and "not well-formed XML" in issues[0]


def test_uri_only_taxon_is_projected_without_an_invented_name():
    record = source()
    del record["taxon"]["name"]
    root = ET.fromstring(npp_jats.build_fragment(record, record["checksum"]))
    keywords = root.findall("kwd-group/kwd")
    assert len(keywords) == 1 and keywords[0].text == record["taxon"]["uri"]


def test_context_schema_drift_blocks(monkeypatch, tmp_path):
    schema = tmp_path / "schema.json"
    schema.write_text('{"type": "object"}')
    resource = npp_jats._resource
    monkeypatch.setattr(
        npp_jats,
        "_resource",
        lambda name: schema if name.endswith("schema.json") else resource(name),
    )
    fragment, issues = npp_jats.project(source(), context(), source()["checksum"])
    assert fragment is None and issues[0].startswith("PROFILE_DRIFT")


def test_output_failure_preserves_previous_artifact_and_verification_layers(
    tmp_path, monkeypatch
):
    from argparse import Namespace

    from bioheaders import cli, npp_report

    out = tmp_path / "artifact.xml"
    out.write_text("prior artifact")
    report = npp_report.build_report(FIX / "spikeset.fhr.fasta")
    original_layers = json.loads(json.dumps(report["layers"]))

    def fail_write(*args, **kwargs):
        raise OSError("simulated disk error")

    monkeypatch.setattr(cli, "write_output", fail_write)
    cli._npp_projection(
        Namespace(
            input=str(FIX / "spikeset.fhr.fasta"),
            context=str(FIX / "context.yaml"),
            jats_out=str(out),
        ),
        report,
    )
    assert out.read_text() == "prior artifact"
    assert report["layers"]["projection"]["outcome"] == "blocked"
    assert "OUTPUT_UNWRITABLE" in report["layers"]["projection"]["issues"][0]
    assert report["outcome"] == "fail"
    for layer, result in original_layers.items():
        assert report["layers"][layer] == result


@pytest.mark.parametrize(
    "spelling",
    [
        "10.5555/EXAMPLE.DATA-NOTE-1",
        "DOI:10.5555/EXAMPLE.DATA-NOTE-1",
        "https://doi.org/10.5555/EXAMPLE.DATA-NOTE-1",
        "http://dx.doi.org/10.5555/example.data%2Dnote-1",
    ],
)
def test_article_identity_guard_compares_equivalent_doi_spellings(spelling):
    record = source()
    record["identifier"] = [spelling]
    fragment, issues = npp_jats.project(record, context(), record["checksum"])
    assert fragment is None and any("IDENTITY_MIXUP" in issue for issue in issues)


def test_dataset_article_doi_case_variant_is_still_an_identity_collision():
    ctx = context()
    ctx["deposit"]["datasetRecord"]["doi"] = ctx["article"]["doi"].upper()
    fragment, issues = npp_jats.project(source(), ctx, source()["checksum"])
    assert fragment is None and any("IDENTITY_MIXUP" in issue for issue in issues)


def test_equivalent_scholarly_article_doi_is_not_a_conflict_or_rewritten():
    record = source()
    record["scholarlyArticle"] = record["scholarlyArticle"].upper()
    fragment, issues = npp_jats.project(record, context(), record["checksum"])
    assert issues == []
    root = ET.fromstring(fragment)
    rows = {
        row.findtext("th"): row.findtext("td") for row in root.findall(".//tbody/tr")
    }
    assert rows["scholarlyArticle"] == record["scholarlyArticle"]


def test_unrecognized_schema_accepted_doi_keeps_exact_identity_guard():
    record = source()
    del record["scholarlyArticle"]
    ctx = context()
    ctx["article"]["doi"] = ctx["deposit"]["datasetRecord"]["doi"] = "10.5555/a b"
    assert npp_jats.context_issues(ctx) == []  # this is admitted by the pinned contract
    fragment, issues = npp_jats.project(record, ctx, record["checksum"])
    assert fragment is None and any("IDENTITY_MIXUP" in issue for issue in issues)
    del ctx["deposit"]["datasetRecord"]
    record["identifier"] = [ctx["article"]["doi"]]
    fragment, issues = npp_jats.project(record, ctx, record["checksum"])
    assert fragment is None and any("IDENTITY_MIXUP" in issue for issue in issues)


def test_distinct_unrecognized_doi_strings_are_not_equal_unknown_keys():
    assert not npp_jats._same_doi("10.5555/a b", "10.5555/c d")
    record = source()
    ctx = context()
    ctx["article"]["doi"] = "10.5555/a b"
    record["scholarlyArticle"] = "10.5555/c d"
    fragment, issues = npp_jats.project(record, ctx, record["checksum"])
    assert fragment is None and any("ARTICLE_DOI_CONFLICT" in issue for issue in issues)


def test_fhr20_record_is_out_of_pinned_scope_and_blocked():
    # Review P2: the vendored slice pins FHR 2.1; a VALID FHR 2.0 record must be
    # refused, not rendered under a 2.1 mapping. The real verified digest is
    # supplied so the refusal comes from the SCOPE gate, not an earlier guard.
    f20 = ROOT / "tests/fixtures/assess/fhr-valid.fhr.fasta"
    frag, issues = npp_jats.project_file(f20, context(), fasta_digest(f20.read_bytes()))
    assert frag is None
    assert any("PROJECTION_REFUSED" in i and "2.1" in i for i in issues), issues


def test_missing_profile_resource_blocks_instead_of_raising(tmp_path, monkeypatch):
    import bioheaders.npp_jats as nj

    def broken(name, *, binary=False):
        raise FileNotFoundError(name)

    monkeypatch.setattr(nj, "_read_resource", broken)
    frag, issues = npp_jats.project(source(), context(), "digest")
    assert frag is None and any(
        "unreadable" in i or "PROJECTION_REFUSED" in i for i in issues
    )


def test_row_order_preserves_nested_object_grouping():
    # The implemented, honest guarantee: input traversal keeps nested objects
    # grouped (contributor rows adjacent), and the accepted golden pins the
    # exact order. A flat crosswalk-order sort was tried and rejected because
    # it destroys that grouping.
    import re as _re

    digest = fasta_digest((FIX / "spikeset.fhr.fasta").read_bytes())
    frag = npp_jats.build_fragment(source(), digest)
    bases = [
        " ".join(
            _re.sub(r"\[\d+\]", "[]", ln.split("<th>")[1].split("</th>")[0]).split()
        )
        for ln in frag.splitlines()
        if ln.startswith("<tr><th>")
    ]
    # every contributor uri row is adjacent to its own block, never re-sorted
    for i, b in enumerate(bases):
        if b == "metadataAuthor[].uri" and i > 0:
            assert bases[i - 1] in (
                "metadataAuthor[].name",
                "metadataAuthor[].uri",
            ), bases[max(0, i - 2) : i + 2]
    # and the golden IS the order contract for this slice:
    golden_bases = [
        _re.sub(r"\[\d+\]", "[]", ln.split("<th>")[1].split("</th>")[0])
        for ln in golden_fragment().splitlines()
        if ln.startswith("<tr><th>")
    ]
    assert bases == golden_bases
