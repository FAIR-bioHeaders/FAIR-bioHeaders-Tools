"""The Galaxy "FAIR-bioHeaders metadata" wrapper keeps user text out of the shell.

Since the tools-iuc #9129 migration the tool passes every parameter through a
Cheetah ``json.dumps`` options configfile straight into the published
``bioheaders metadata --json`` interface; the old ``fair_bioheaders_metadata.py``
helper is retired. Text parameters are not sanitized (so quotes, backslashes
and $ reach bioheaders unchanged); that is safe only because the command holds
nothing but Galaxy-controlled names and user text never reaches it. These
structural checks pin that boundary, and the integration checks re-execute the
same guarantees against the installed published CLI (raw-value round trips,
repeated fields, malformed and hostile refusals, byte identity).
"""

import json
import re
import shutil
import subprocess
import xml.etree.ElementTree as ET
from pathlib import Path

import pytest

TOOL_DIR = Path(__file__).resolve().parents[1] / "galaxy" / "tools" / "fair_bioheaders"
TOOL_XML = TOOL_DIR / "fair_bioheaders_metadata.xml"
HELPER = TOOL_DIR / "fair_bioheaders_metadata.py"

# The only names the command may interpolate: the options configfile plus the
# Galaxy-controlled output path and format select. Never a user value.
ALLOWED = {"options", "output_format", "output"}

# The documented JSON option keys the configfile must serialize (the shape
# accepted by `bioheaders metadata --json`, issue #197).
OPTION_KEYS = [
    "genome",
    "genome-synonym",
    "taxon-name",
    "taxon-id",
    "version",
    "metadata-author",
    "assembly-author",
    "date-created",
    "masking",
    "stats-from",
    "instrument",
    "assembly-software",
    "assembly-protocol",
    "documentation",
    "accession",
    "accession-url",
    "identifier",
    "reuse-conditions",
    "related-link",
    "voucher-specimen",
    "scholarly-article",
    "funding",
    "seqcol-id",
    "stat",
    "extra",
]


def element_text(element: ET.Element | None, what: str) -> str:
    assert element is not None, f"missing {what}"
    assert element.text is not None, f"empty {what}"
    return element.text


def command_text() -> str:
    return element_text(tool_root().find("command"), "command")


def tool_root() -> ET.Element:
    return ET.parse(TOOL_XML).getroot()


def configfile_text() -> str:
    configfiles = tool_root().find("configfiles")
    assert configfiles is not None, "missing configfiles"
    for child in configfiles:
        if child.tag == "configfile" and child.get("name") == "options":
            return element_text(child, "options configfile")
    raise AssertionError("no options configfile")


def test_helper_is_retired():
    assert not HELPER.exists(), "the superseded helper must not ship again"
    assert "__tool_directory__" not in TOOL_XML.read_text(encoding="utf-8")


def test_command_uses_only_galaxy_controlled_names():
    command = command_text()
    assert "#" not in command, "no Cheetah directives in the command"
    names = set(re.findall(r"\$\{?([A-Za-z_][A-Za-z0-9_]*)", command))
    assert names == ALLOWED, f"the command may only use {sorted(ALLOWED)}"
    assert "@" not in command, "no macro tokens in the command"
    assert "--json" in command, "values must reach bioheaders only via the JSON file"


def test_user_text_reaches_only_the_json_configfile():
    configfile = configfile_text()
    assert "#import json" in configfile
    assert "$json.dumps(" in configfile
    for key in OPTION_KEYS:
        assert f"'{key}'" in configfile, f"option {key} missing from the configfile"
    root = tool_root()
    names = {param.get("name") for param in root.iter("param")}
    names |= {
        param.get("name")
        for macro in root.iter("xml")
        for param in macro.iter("param")
        if param.get("name")
    }
    leaked = {
        name
        for name in names
        if name and name not in ALLOWED and re.search(rf"\${{?{name}\b", command_text())
    }
    assert not leaked, f"parameters in the command: {sorted(leaked)}"


NASTY = "a\\'b \\\\ \"c\" $(touch injected) ${HOME} `id` $'\\x41' %s; | & \\"


def options(**overrides):
    """The options document the configfile produces for hostile input:
    json.dumps writes Galaxy's unset optional values as null."""
    record = {
        "genome": NASTY,
        "genome-synonym": ["-x", "second synonym"],
        "taxon-name": "Homo sapiens",
        "taxon-id": "9606",
        "version": "1",
        "metadata-author": [
            {"name": "O'Neil", "orcid": "https://orcid.org/0000-0002-1825-0097"},
            {"name": "Second Author", "orcid": None},
        ],
        "assembly-author": [{"name": "$(id)", "orcid": None}],
        "date-created": "2026-01-02",
        "masking": "unknown",
        "stats-from": None,
        "instrument": [],
        "assembly-software": [
            {"name": "a\\b", "version": None, "uri": "https://x.org/?a=b"},
            {"name": "YaHS", "version": "1.2", "uri": None},
        ],
        "assembly-protocol": None,
        "documentation": None,
        "accession": None,
        "accession-url": None,
        "identifier": ["insdc.gca:GCA_000001405.29", "other:id-2"],
        "reuse-conditions": None,
        "related-link": [],
        "voucher-specimen": None,
        "scholarly-article": None,
        "funding": "`x`",
        "seqcol-id": None,
        "stat": [{"key": "readTechnology", "value": "hi\\fi"}],
        "extra": [{"key": "x-note", "value": "a: b # c"}],
    }
    record.update(overrides)
    return record


def has_json_interface():
    if shutil.which("bioheaders") is None:
        return False
    result = subprocess.run(
        ["bioheaders", "metadata", "--help"], capture_output=True, text=True
    )
    return "--json" in result.stdout + result.stderr


needs_cli = pytest.mark.skipif(
    not has_json_interface(),
    reason="no installed bioheaders with `metadata --json` on PATH",
)


def run_metadata(tmp_path, opts, fmt="json", out_name="out.dat"):
    opts_file = tmp_path / f"options-{out_name}.json"
    opts_file.write_text(json.dumps(opts), encoding="utf-8")
    output = tmp_path / out_name
    result = subprocess.run(
        [
            "bioheaders",
            "metadata",
            "--json",
            str(opts_file),
            "--format",
            fmt,
            "--output",
            str(output),
        ],
        capture_output=True,
        text=True,
        cwd=tmp_path,
    )
    return result, output


@needs_cli
def test_raw_value_round_trip_and_injection_negative(tmp_path):
    result, output = run_metadata(tmp_path, options())
    assert result.returncode == 0, result.stderr
    record = json.loads(output.read_text(encoding="utf-8"))
    # every hostile character survives unchanged; user text never met a shell
    assert record["genome"] == NASTY
    assert record["funding"] == "`x`"
    assert not (tmp_path / "injected").exists(), "command substitution must not run"
    # repeated fields all arrive
    assert record["genomeSynonym"] == ["-x", "second synonym"]
    assert [a["name"] for a in record["metadataAuthor"]] == ["O'Neil", "Second Author"]
    assert record["metadataAuthor"][0]["uri"] == "https://orcid.org/0000-0002-1825-0097"
    assert "uri" not in record["metadataAuthor"][1]
    assert record["identifier"] == ["insdc.gca:GCA_000001405.29", "other:id-2"]
    assert record["vitalStats"]["readTechnology"] == "hi\\fi"
    assert record["x-note"] == "a: b # c"


@needs_cli
def test_byte_identity_of_repeated_runs(tmp_path):
    result_a, out_a = run_metadata(tmp_path, options(), out_name="a.dat")
    result_b, out_b = run_metadata(tmp_path, options(), out_name="b.dat")
    assert result_a.returncode == 0 and result_b.returncode == 0
    assert (
        out_a.read_bytes() == out_b.read_bytes()
    ), "the same options must give byte-identical metadata"


@needs_cli
@pytest.mark.parametrize(
    "bad", ["a\nb", "a\rb", "a\x00b", "a\x1bb", "a\x85b", "a\u2028b", "a\u2029b"]
)
def test_control_characters_are_refused(tmp_path, bad):
    result, output = run_metadata(tmp_path, options(genome=bad))
    assert result.returncode != 0
    assert "control or line-break character" in result.stderr
    assert not output.exists()


@needs_cli
def test_malformed_and_unknown_inputs_are_refused(tmp_path):
    bad_json = tmp_path / "broken.json"
    bad_json.write_text("{not json", encoding="utf-8")
    result = subprocess.run(
        [
            "bioheaders",
            "metadata",
            "--json",
            str(bad_json),
            "--format",
            "json",
            "--output",
            str(tmp_path / "o"),
        ],
        capture_output=True,
        text=True,
        cwd=tmp_path,
    )
    assert result.returncode != 0
    result, output = run_metadata(tmp_path, options(**{"no-such-option": "x"}))
    assert result.returncode != 0, "unknown JSON keys are an error (issue #197)"
    assert "unknown key" in result.stderr
    assert not output.exists()
    # an empty required value is refused too (fail-closed)
    result, _ = run_metadata(tmp_path, options(documentation=""))
    assert result.returncode != 0


@needs_cli
def test_orcid_and_date_negatives(tmp_path):
    result, _ = run_metadata(
        tmp_path,
        options(
            **{
                "metadata-author": [
                    {"name": "X", "orcid": "https://orcid.org/0000-0002-1825-0096"}
                ]
            }
        ),
    )
    assert result.returncode != 0, "ORCID check digit must be enforced"
    result, _ = run_metadata(tmp_path, options(**{"date-created": "2026-02-30"}))
    assert result.returncode != 0, "impossible dates must be refused"


@needs_cli
def test_yaml_output_and_stats_from(tmp_path):
    fasta = tmp_path / "a.fasta"
    fasta.write_text(">s1\nACGTACGTAC\n>s2\nGG\n", encoding="utf-8")
    result, output = run_metadata(
        tmp_path, options(**{"stats-from": str(fasta)}), fmt="yaml"
    )
    assert result.returncode == 0, result.stderr
    text = output.read_text(encoding="utf-8")
    assert "schema: https://w3id.org/fair-bioheaders/fhr/v" in text
    assert "totalBasePairs: 12" in text
    assert "numberContigs: 2" in text
