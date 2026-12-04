# SPDX-License-Identifier: MPL-2.0
"""Focused regressions; no live Galaxy or credentials required."""

import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import run_roundtrip as rt
import yaml
from gxformat2.converter import python_to_workflow


class Controls(unittest.TestCase):
    def native(self):
        return python_to_workflow(
            yaml.safe_load((rt.HERE / "author-roundtrip.gxwf.yml").read_text())
        )

    def trip(self, directory):
        t = rt.Trip.__new__(rt.Trip)
        t.out = Path(directory)
        t.receipt = {"gates": {}, "identity": {}}
        t.gi = Mock()
        return t

    def test_history_dataset_discriminator(self):
        t = rt.Trip.__new__(rt.Trip)
        t.history = "h"
        t.gi = Mock()
        t.gi.histories.show_history.return_value = [
            {"id": "d1", "history_content_type": "dataset"},
            {"id": "c1", "history_content_type": "dataset_collection"},
            {"id": "d2", "history_content_type": "dataset"},
        ]
        self.assertEqual([d["id"] for d in t.contents()], ["d1", "d2"])

    def test_workflow_converts_real_format2(self):
        rt.workflow_contract(self.native())

    def test_workflow_rejects_lost_state(self):
        native = self.native()
        step = next(
            s
            for s in native["steps"].values()
            if s.get("tool_id") == "fair_bioheaders_metadata"
        )
        step["tool_state"] = "{}"
        with self.assertRaises(ValueError):
            rt.workflow_contract(native)

    def test_workflow_rejects_fixture_verification(self):
        native = self.native()
        steps = list(native["steps"].values())
        verify = next(
            s for s in steps if s.get("label") == "Verify the combined output"
        )
        fixture = next(
            s
            for s in steps
            if s.get("label")
            == "Embed header + checksum (fixture metadata; golden leg)"
        )
        verify["input_connections"]["input"][0]["id"] = fixture["id"]
        with self.assertRaises(ValueError):
            rt.workflow_contract(native)

    def test_missing_workflow_records_failed_gate(self):
        with tempfile.TemporaryDirectory() as d:
            t = self.trip(d)
            with self.assertRaises(SystemExit):
                rt.import_workflow(t, Path(d) / "missing.yml")
            self.assertFalse(t.receipt["gates"]["G7_gxwf_imports"]["pass"])
            t.gi.workflows.import_workflow_dict.assert_not_called()

    def test_import_checks_exported_workflow(self):
        with tempfile.TemporaryDirectory() as d:
            t = self.trip(d)
            t.gi.workflows.import_workflow_dict.return_value = {"id": "w"}
            t.gi.workflows.export_workflow_dict.return_value = self.native()
            rt.import_workflow(t, rt.HERE / "author-roundtrip.gxwf.yml")
            self.assertTrue(t.receipt["gates"]["G7_gxwf_imports"]["pass"])
            t.gi.workflows.export_workflow_dict.assert_called_once_with("w")

    def test_wrong_learner_rejected_before_upload(self):
        with tempfile.TemporaryDirectory() as d:
            t = self.trip(d)
            path = Path(d) / "wrong.fasta"
            path.write_bytes(b">wrong\nACGT\n")
            with self.assertRaises(SystemExit):
                rt.check_learner(t, path)
            self.assertFalse(t.receipt["gates"]["G8_learner_identity"]["pass"])
            t.gi.tools.upload_file.assert_not_called()

    def test_known_learner_digest_control(self):
        with tempfile.TemporaryDirectory() as d:
            t = self.trip(d)
            path = Path(d) / "fixture"
            path.write_bytes(b"local positive control")
            with patch.object(rt, "LEARNER_SHA256", rt.sha(path.read_bytes())):
                self.assertEqual(rt.check_learner(t, path), path.read_bytes())
            self.assertTrue(t.receipt["gates"]["G8_learner_identity"]["pass"])

    def test_cleanup_only_owns_private_group(self):
        script = (rt.HERE / "run_local.sh").read_text()
        cleanup = script[
            script.index("cleanup() {") : script.index("trap cleanup EXIT")
        ]
        owned = subprocess.Popen(["sleep", "30"], start_new_session=True)
        unrelated = subprocess.Popen(["sleep", "30"], start_new_session=True)
        try:
            subprocess.run(
                ["bash", "-c", f"PLANEMO={owned.pid}\n{cleanup}\ncleanup"], check=True
            )
            owned.wait(timeout=5)
            self.assertIsNone(unrelated.poll())
        finally:
            for child in [owned, unrelated]:
                if child.poll() is None:
                    child.terminate()
                child.wait()


if __name__ == "__main__":
    unittest.main()
