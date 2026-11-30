"""Regression controls for the compatibility-suite filter."""

import shutil
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

from prepare_galaxy26_tests import BASELINE, prepare


class BaselineTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / "tools"
        shutil.copytree(
            Path(__file__).resolve().parents[1] / "galaxy/tools/fair_bioheaders",
            self.root,
        )

    def test_preserves_every_non_pearson_test(self):
        before = {}
        for name in BASELINE:
            tests = ET.parse(self.root / f"fair_bioheaders_{name}.xml").findall(
                "tests/test"
            )
            before[name] = [
                ET.tostring(test)
                for test in tests
                if not any(
                    p.get("ftype") == "pearson_fasta" for p in test.iter("param")
                )
            ]
        prepare(self.root)
        for name, count in BASELINE.items():
            tests = ET.parse(self.root / f"fair_bioheaders_{name}.xml").findall(
                "tests/test"
            )
            self.assertEqual(len(tests), count)
            self.assertEqual([ET.tostring(test) for test in tests], before[name])

    def test_missing_baseline_test_fails_before_writing(self):
        path = self.root / "fair_bioheaders_strip.xml"
        tree = ET.parse(path)
        tests = tree.getroot().find("tests")
        tests.remove(tests.find("test"))
        tree.write(path)
        original = {p: p.read_bytes() for p in self.root.glob("*.xml")}
        with self.assertRaisesRegex(ValueError, "expected 9 baseline tests"):
            prepare(self.root)
        self.assertEqual({p: p.read_bytes() for p in original}, original)

    def test_missing_pearson_test_fails(self):
        prepare(self.root)
        with self.assertRaisesRegex(ValueError, "expected 1 Pearson tests"):
            prepare(self.root)


if __name__ == "__main__":
    unittest.main()
