#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

"""Gloria — Galaxy author FH* round trip (Specification #305 slice G15-2B).

One reproducible local execution of the complete author journey on the NATIVE
pearson_fasta datatype (#24967, Galaxy 27+): metadata generation -> combine ->
verify (proving the ORIGINAL HEADED bytes reach the check, with no implicit
pearson->fasta conversion) -> strip (restoring the exact original payload).
Includes the tamper controls that show a SUCCESSFULLY COMPLETED verify job
whose report says FAILED, and the fail-job contrast.

Gates are fail-closed; every claim in the receipt is measured in THIS run:

  G1 sniff     the headed FASTA auto-detects to pearson_fasta (native datatype)
  G2 meta      the generated YAML is the expected pre-combine intermediate
               (FAILED: "'checksum' is a required property"); G3b: combine
               accepts it and the resulting header VERIFIES with "Checksum
               verified." — the real metadata-correctness gate
  G3 golden    combine(fixture YAML, plain FASTA) == the repo's golden headed file
  G4 native    verify on a pearson_fasta dataset consumes THAT dataset id, its
               bytes are the original headed bytes, no extra dataset appears,
               and the report says PASSED with "Checksum verified."
  G5 tamper    a checksum-mismatch headed file: on_failure=report -> job state
               ok but "Result: FAILED"; on_failure=fail -> job error
  G6 circle    strip of the combine output is byte-identical to the original
               plain FASTA (and, with --learner, to the learner file)
  G7 import    the shipped .gxwf.yml workflow definition imports successfully

Usage:
  python3 run_roundtrip.py --url http://127.0.0.1:PORT --key ADMIN_KEY \
      [--learner /path/to/S288C_R64-1-1.fasta] [--outdir receipt-dir]

The Galaxy server must serve the five fair_bioheaders wrappers (planemo serve
from the tools directory; see README.md). No write access to any repository
pin or wrapper file is required or performed.
"""

import argparse
import hashlib
import json
import re
import sys
import time
from pathlib import Path

from bioblend.galaxy import GalaxyInstance

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parent / "tools" / "fair_bioheaders"
TEST_DATA = TOOLS / "test-data"
GOLDEN_HEADED = TEST_DATA / "example.fhr.fasta"
PLAIN = TEST_DATA / "genome.fasta"
FIXTURE_YAML = TEST_DATA / "example.fhr.yaml"
TAMPERED = TEST_DATA / "checksum-mismatch.fhr.fasta"
LEARNER_SHA256 = "dbf065ffc3f5bbaa7554ef53c6861399eecc597fe058df5f81ba557944e3f86b"


def sha(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


class Trip:
    def __init__(self, url, key, outdir):
        admin = GalaxyInstance(url, key=key)
        # Planemo's single-user master key is not a real user; histories and
        # jobs run as a disposable local user created through the admin key.
        name = f"roundtrip-{int(time.time())}"
        user = admin.users.create_local_user(
            name, f"{name}@example.org", "roundtrip-" + name
        )
        ukey = admin.users.create_user_apikey(user["id"])
        self.gi = GalaxyInstance(url, key=ukey)
        self.admin = admin  # job-level forensics (job_stderr/command) need admin
        self.receipt = {"gates": {}, "steps": [], "tools": {}, "identity": {}}
        self.out = outdir
        self.history = self.gi.histories.create_history("FH* native round trip")["id"]

    def _flush(self):
        (self.out / "roundtrip-receipt.json").write_text(
            json.dumps(self.receipt, indent=1) + "\n"
        )

    def gate(self, name, ok, **evidence):
        self.receipt["gates"][name] = {"pass": bool(ok), **evidence}
        self._flush()
        if not ok:
            raise SystemExit(f"GATE {name} FAILED: {json.dumps(evidence)[:600]}")

    def contents(self):
        c = self.gi.histories.show_history(self.history, contents=True) or []
        # History summary records use history_content_type, not model_class.
        return [d for d in c if d.get("history_content_type") == "dataset"]

    def run(self, label, tool_id, params, expect="ok"):
        before = {d["id"] for d in self.contents()}
        r = self.gi.tools.run_tool(self.history, tool_id, params, input_format="21.01")
        job_id = r["jobs"][0]["id"]
        state = None
        for _ in range(300):
            state = self.gi.jobs.show_job(job_id)["state"]
            if state in ("ok", "error", "deleted", "failed"):
                break
            time.sleep(2)
        details = self.gi.jobs.show_job(job_id, full_details=True)
        inputs = {
            pname: [i["id"] for i in (ilist if isinstance(ilist, list) else [ilist])]
            for pname, ilist in (details.get("inputs") or {}).items()
        }
        new = [d for d in self.contents() if d["id"] not in before]

        def ext_of(d):
            return d.get("file_ext") or d.get("extension")

        step = {
            "label": label,
            "job_id": job_id,
            "state": state,
            "consumed_inputs": inputs,
            "before_ids": sorted(before),
            "created_datasets": [
                {"id": d["id"], "ext": ext_of(d), "name": d.get("name")} for d in new
            ],
        }
        self.receipt["steps"].append(step)
        self._flush()
        if state != expect:
            details = self.admin.jobs.show_job(job_id, full_details=True)
            sys.stderr.write(
                f"\n{label}: state={state} expected={expect}\n"
                f"--- tool_stderr ---\n{(details.get('job_stderr') or details.get('stderr') or '')[-2500:]}\n"
                f"--- command ---\n{(details.get('job_command_line') or '')[:1200]}\n"
                f"--- stdout tail ---\n{(details.get('job_stdout') or '')[-800:]}\n"
            )
            self._flush()
            raise SystemExit(f"{label}: job state {state}, expected {expect}")
        return r, step

    def upload(self, path: Path, label):
        # file_type=auto proves the SNIFFER assigns pearson_fasta (gate G1);
        # to_posix_lines=False preserves exact bytes.
        r = self.gi.tools.upload_file(
            str(path), self.history, file_type="auto", to_posix_lines=False
        )
        did = r["outputs"][0]["id"]
        for _ in range(300):
            d = self.gi.datasets.show_dataset(did)
            if d["state"] in ("ok", "error"):
                break
            time.sleep(2)
        self.receipt["steps"].append(
            {"label": f"upload {label}", "dataset": {"id": did, "ext": d["file_ext"]}}
        )
        self._flush()
        return did, d["file_ext"]


def check_learner(t, path):
    data = path.read_bytes()
    t.gate(
        "G8_learner_identity",
        sha(data) == LEARNER_SHA256,
        expected_sha256=LEARNER_SHA256,
        actual_sha256=sha(data),
        source="doi:10.5281/zenodo.24612254",
    )
    return data


def workflow_contract(native):
    """Check imported tool state and the generated-metadata journey wiring."""
    steps = list(native["steps"].values())
    by_label = {step.get("label"): step for step in steps}
    generated = by_label["Draft FHR metadata (author form)"]
    combined = by_label["Embed header + checksum (generated metadata)"]
    verified = by_label["Verify the combined output"]
    state = generated["tool_state"]
    if isinstance(state, str):
        state = json.loads(state)
    if state.get("genome") != "Round-trip synthetic genome":
        raise ValueError("generated metadata state lost")
    state = verified["tool_state"]
    if isinstance(state, str):
        state = json.loads(state)
    if state.get("on_failure") != "fail":
        raise ValueError("strict verification state lost")
    for step, name, source in (
        (combined, "metadata", generated),
        (verified, "input", combined),
    ):
        links = step["input_connections"][name]
        if isinstance(links, dict):
            links = [links]
        if (
            len(links) != 1
            or str(links[0]["id"]) != str(source["id"])
            or links[0]["output_name"] != "output"
        ):
            raise ValueError("workflow connection does not follow generated metadata")


def import_workflow(t, wf_path):
    try:
        import yaml

        wf_obj = yaml.safe_load(wf_path.read_text())
        wfid = t.gi.workflows.import_workflow_dict(wf_obj)["id"]
        native = t.gi.workflows.export_workflow_dict(wfid)
        workflow_contract(native)
        t.receipt["identity"]["workflow_import_id"] = wfid
        t.gate(
            "G7_gxwf_imports",
            True,
            workflow_id=wfid,
            imported_state_and_wiring_verified=True,
        )
    except Exception as e:  # noqa: BLE001 - honest gate failure
        t.gate("G7_gxwf_imports", False, error=str(e)[:300])


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", required=True)
    ap.add_argument("--key", required=True)
    ap.add_argument(
        "--learner",
        type=Path,
        help="optional learner-scale plain FASTA (reuse of the deposited R6 fixture)",
    )
    ap.add_argument("--outdir", type=Path, default=Path.cwd() / "roundtrip-out")
    a = ap.parse_args()
    a.outdir.mkdir(parents=True, exist_ok=True)
    t = Trip(a.url, a.key, a.outdir)

    ident = t.gi.config.get_version()
    t.receipt["identity"]["galaxy_version"] = ident
    for tool_id in (
        "fair_bioheaders_metadata",
        "fair_bioheaders_combine",
        "fair_bioheaders_verify",
        "fair_bioheaders_strip",
    ):
        try:
            tool = t.gi.tools.show_tool(tool_id)
            t.receipt["tools"][tool_id] = {
                "version": tool.get("version"),
                "name": tool.get("name"),
                "id": tool.get("id"),
            }
        except Exception as e:  # noqa: BLE001 - honest ledger gap
            t.receipt["tools"][tool_id] = {"error": str(e)[:160]}
    t._flush()

    plain_sha = sha(PLAIN.read_bytes())
    golden_sha = sha(GOLDEN_HEADED.read_bytes())
    tampered_sha = sha(TAMPERED.read_bytes())

    # G1 — native sniff of the headed fixture (upload does not force the extension).
    headed_id, headed_ext = t.upload(GOLDEN_HEADED, "golden headed")
    t.gate(
        "G1_sniff_pearson_fasta",
        headed_ext == "pearson_fasta",
        extension=headed_ext,
        dataset=headed_id,
        note="auto-detected on the native #24967 datatype; bytes preserved (checked in G4)",
    )
    plain_id, plain_ext = t.upload(PLAIN, "plain genome")
    t.receipt["identity"]["plain_extension"] = plain_ext

    # G2 — the metadata tool's generated YAML is an intermediate: it lacks the
    # checksum combine computes. Its honest gate is the exact schema message,
    # and the real correctness gate is G3b: combine accepts it and the
    # resulting header verifies with "Checksum verified."
    meta_r, _ = t.run(
        "metadata generate",
        "fair_bioheaders_metadata",
        {
            "genome": "Round-trip synthetic genome",
            "taxon_name": "Homo sapiens",
            "taxon_id": 9606,
            "assembly_version": "0.0.1",
            "metadata_authors": [{"name": "Adam Wright"}],
            "assembly_authors": [{"name": "David Molik"}],
            "date_created": "2026-01-02",
            "masking": "not-masked",
            "output_format": "yaml",
        },
    )
    meta_id = meta_r["outputs"][0]["id"]
    vmeta, _ = t.run(
        "verify generated metadata (pre-combine)",
        "fair_bioheaders_verify",
        {"input": {"src": "hda", "id": meta_id}, "on_failure": "report"},
    )
    meta_report = t.gi.datasets.download_dataset(vmeta["outputs"][0]["id"]).decode()
    t.gate(
        "G2_generated_yaml_incomplete_until_combine",
        "Result: FAILED" in meta_report
        and "'checksum' is a required property" in meta_report,
        report_head=meta_report[:220],
        note="expected intermediate state: the metadata tool drafts fields; combine computes the checksum",
    )
    gen_comb, _ = t.run(
        "combine generated metadata",
        "fair_bioheaders_combine",
        {
            "metadata": {"src": "hda", "id": meta_id},
            "input": {"src": "hda", "id": plain_id},
            "compressed": False,
        },
    )
    gen_id = gen_comb["outputs"][0]["id"]
    gver, _ = t.run(
        "verify combined (generated metadata)",
        "fair_bioheaders_verify",
        {"input": {"src": "hda", "id": gen_id}, "on_failure": "fail"},
    )
    gen_report = t.gi.datasets.download_dataset(gver["outputs"][0]["id"]).decode()
    t.gate(
        "G3b_generated_metadata_combines_and_verifies",
        "Result: PASSED" in gen_report and "Checksum verified." in gen_report,
        report_head=gen_report[:220],
    )

    # G3 — combine through Galaxy reproduces the golden headed bytes exactly.
    fixture_yaml_id, _ = t.upload(FIXTURE_YAML, "fixture yaml")
    comb_r, comb_step = t.run(
        "combine fixture",
        "fair_bioheaders_combine",
        {
            "metadata": {"src": "hda", "id": fixture_yaml_id},
            "input": {"src": "hda", "id": plain_id},
            "compressed": False,
        },
    )
    comb_id = comb_r["outputs"][0]["id"]
    comb_bytes = t.gi.datasets.download_dataset(comb_id)
    comb_ext = t.gi.datasets.show_dataset(comb_id)["file_ext"]
    t.gate(
        "G3_combine_golden_bytes",
        sha(comb_bytes) == golden_sha,
        combined_sha256=sha(comb_bytes),
        golden_sha256=golden_sha,
        combined_extension=comb_ext,
    )

    # G4 — the hazard fix: verify on a pearson_fasta dataset consumes the
    # ORIGINAL dataset and bytes; no hidden converter copy is produced.
    ver_r, ver_step = t.run(
        "verify native pearson_fasta",
        "fair_bioheaders_verify",
        {"input": {"src": "hda", "id": headed_id}, "on_failure": "fail"},
    )
    report_id = ver_r["outputs"][0]["id"]
    # dataset registration in history contents can lag the job completion by a
    # poll; settle before diffing (gate stays strict afterwards).
    for _ in range(30):
        if any(d["id"] == report_id for d in t.contents()):
            break
        time.sleep(2)
    consumed = ver_step["consumed_inputs"].get("input", [])
    arrived = t.gi.datasets.download_dataset(headed_id)
    report = t.gi.datasets.download_dataset(report_id).decode()
    now = t.contents()
    created = [d for d in now if d["id"] not in set(ver_step["before_ids"])]
    m = re.search(r"^Checked with: (.+)$", report, re.M)
    t.receipt["identity"]["toolkit_report_line"] = m and m.group(1)
    t.gate(
        "G4_no_silent_conversion",
        consumed == [headed_id]
        and sha(arrived) == golden_sha  # the stored headed bytes are intact
        and "Result: PASSED" in report
        and "Checksum verified." in report
        and {d["id"] for d in created} == {o["id"] for o in ver_r["outputs"]},
        consumed_input_datasets=consumed,
        original_dataset=headed_id,
        arrived_bytes_sha256=sha(arrived),
        headed_sha256=golden_sha,
        datasets_created_note=(
            "an implicit pearson->fasta conversion would consume a NEW "
            "dataset id and show its digested bytes; the job consumed the "
            "original upload id and the original headed digest"
        ),
        datasets_present=[d["id"] for d in created],
        report_head=report[:300],
    )

    # G5 — a completed report job may still report FAILED (tampered bytes),
    # and the same input with on_failure=fail errors the job.
    tam_id, tam_ext = t.upload(TAMPERED, "tampered headed")
    bad_r, bad_step = t.run(
        "verify tampered, report mode",
        "fair_bioheaders_verify",
        {"input": {"src": "hda", "id": tam_id}, "on_failure": "report"},
        expect="ok",
    )
    bad_report = t.gi.datasets.download_dataset(bad_r["outputs"][0]["id"]).decode()
    t.run(
        "verify tampered, fail mode",
        "fair_bioheaders_verify",
        {"input": {"src": "hda", "id": tam_id}, "on_failure": "fail"},
        expect="error",
    )
    t.gate(
        "G5_tamper_report_vs_job",
        tam_ext == "pearson_fasta"
        and bad_step["state"] == "ok"
        and "Result: FAILED" in bad_report
        and "Checksum verification failed" in bad_report
        and sha(t.gi.datasets.download_dataset(tam_id)) == tampered_sha,
        tamper_dataset_extension=tam_ext,
        job_state=bad_step["state"],
        tamper_report_head=bad_report[:300],
        tampered_sha256=tampered_sha,
    )

    # G6 — the circle closes: strip of the NATIVE pearson_fasta dataset
    # recovers the exact original plain bytes.
    strip_r, strip_step = t.run(
        "strip native pearson_fasta",
        "fair_bioheaders_strip",
        {"input": {"src": "hda", "id": headed_id}, "metadata_format": "none"},
        expect="ok",
    )
    stripped_id = strip_r["outputs"][0]["id"]
    recovered = t.gi.datasets.download_dataset(stripped_id)
    rec_ext = t.gi.datasets.show_dataset(stripped_id)["file_ext"]
    gates = {
        "G6_strip_recovers_original": sha(recovered) == plain_sha,
        "G6_output_extension_fasta": rec_ext == "fasta",
    }
    for g, ok in gates.items():
        t.gate(
            g,
            ok,
            recovered_sha256=sha(recovered),
            plain_sha256=plain_sha,
            output_extension=rec_ext,
        )

    # Optional learner-scale leg (reuse of the deposited SGD R6 fixture).
    if a.learner:
        lbytes = check_learner(t, a.learner)
        lsha = sha(lbytes)
        lid, lext = t.upload(a.learner, "learner R6 plain")
        t.gate(
            "G8_learner_sniff_plain",
            lext == "fasta",
            extension=lext,
            learner_sha256=lsha,
        )
        lc_r, _ = t.run(
            "combine learner",
            "fair_bioheaders_combine",
            {
                "metadata": {"src": "hda", "id": meta_id},
                "input": {"src": "hda", "id": lid},
                "compressed": False,
            },
        )
        lc_id = lc_r["outputs"][0]["id"]
        lv, _ = t.run(
            "verify learner headed",
            "fair_bioheaders_verify",
            {"input": {"src": "hda", "id": lc_id}, "on_failure": "fail"},
        )
        lv_rep = t.gi.datasets.download_dataset(lv["outputs"][0]["id"]).decode()
        ls_r, _ = t.run(
            "strip learner",
            "fair_bioheaders_strip",
            {"input": {"src": "hda", "id": lc_id}, "metadata_format": "none"},
        )
        ls_bytes = t.gi.datasets.download_dataset(ls_r["outputs"][0]["id"])
        t.gate(
            "G9_learner_round_trip",
            "Result: PASSED" in lv_rep and sha(ls_bytes) == lsha,
            learner_bytes=lbytes and len(lbytes),
            learner_sha256=lsha,
            recovered_sha256=sha(ls_bytes),
        )

    # G7 — the shipped workflow definition imports on this server.
    wf_path = HERE / "author-roundtrip.gxwf.yml"
    import_workflow(t, wf_path)

    t.receipt["identity"]["history_id"] = t.history
    t.receipt["identity"]["url"] = a.url
    t._flush()
    print("ROUND TRIP PASS — all gates:", ", ".join(t.receipt["gates"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
