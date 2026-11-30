"""Remove only native Pearson tests from the temporary Galaxy 26.1 suite."""

import argparse
import xml.etree.ElementTree as ET
from pathlib import Path

BASELINE = {"verify": 16, "convert": 11, "strip": 9, "combine": 11, "metadata": 13}


def prepare(root: Path) -> None:
    pending = []
    for name, expected in BASELINE.items():
        path = root / f"fair_bioheaders_{name}.xml"
        tree = ET.parse(path)
        tests = tree.getroot().find("tests")
        if tests is None:
            raise ValueError(f"{name}: missing tests")
        original = list(tests.findall("test"))
        pearson = [
            test
            for test in original
            if any(p.get("ftype") == "pearson_fasta" for p in test.iter("param"))
        ]
        expected_removed = 0 if name == "metadata" else 1
        if len(pearson) != expected_removed:
            raise ValueError(f"{name}: expected {expected_removed} Pearson tests")
        retained = [ET.tostring(test) for test in original if test not in pearson]
        if len(retained) != expected:
            raise ValueError(
                f"{name}: expected {expected} baseline tests, got {len(retained)}"
            )
        for test in pearson:
            tests.remove(test)
        # Serialization may escape CDATA, but every baseline test must be intact.
        data = ET.tostring(tree.getroot(), encoding="utf-8", xml_declaration=True)
        rebuilt = ET.fromstring(data).findall("tests/test")
        if [ET.tostring(test) for test in rebuilt] != retained:
            raise ValueError(f"{name}: baseline test identity changed")
        pending.append((path, data))
        print(f"{name}: retained {expected}, removed {len(pearson)}")
    # Validate the whole suite before changing any temporary wrapper.
    for path, data in pending:
        path.write_bytes(data)
    print(f"Galaxy 26.1 baseline: {sum(BASELINE.values())} tests")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    prepare(parser.parse_args().root)
