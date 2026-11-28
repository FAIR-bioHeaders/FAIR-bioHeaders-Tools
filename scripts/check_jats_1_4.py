#!/usr/bin/env python3
"""Offline JATS 1.4 Archiving XSD validation for the NPP projection fragment.

Purpose (FAIR-bioHeaders-Tools#169 line, review follow-up):
validate the ELEMENTS emitted by the accepted NPP slice's projection - in
their intended document contexts - against the NLM JATS **Archiving and
Publishing 1.4** schema set, fully offline from the vendored closure in
``tests/data/jats14/xsd/`` (sha256 manifest + scoped license notice beside it;
35 vendored files, 34 in the active import closure - ``mathml2/common/xlink-href.xsd``
is retained upstream material not transitively referenced).

Why Archiving 1.4: it is the tag set the ACCEPTED crosswalk itself pins
(``targets.jats.reference = jats.nlm.nih.gov/archiving/tag-library/1.4``,
NISO Z39.96-2024 per the recorded Q3 decision). Conclusions here are about
that pinned target ONLY: passing wrapped fragments is NOT validity against
other JATS packages or versions (Publishing-only content models differ), is
NOT full-article validity (the wrapper shells are deliberately minimal and
fictitious), and is NOT production venue or Janeway compatibility (Q3b,
open - specification #292).

Known accepted-golden defects are registered expectations, not accidents:
``EXPECTED_CURRENT_DEFECTS`` marks the elements that FAIL against the pinned
target because the accepted 0.1.0-draft.2 fixture/harness carries them
(kwd/@specific-use is not legal JATS 1.4). Specification PR #308/#309
corrects the owning lane; after that correction lands, the re-pin PR flips
these expectations to pass and the tools emitter aligns. Do not "fix" that
here by editing a pinned authority copy.

Usage:  python3 scripts/check_jats_1_4.py [accepted-fragment.xml]
Exit:   0 when observed results equal the registered expectations table.
"""

import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DATA = ROOT / "tests" / "data" / "jats14"
XSD = DATA / "xsd" / "JATS-archivearticle1-4.xsd"
FRAGMENT = DATA / "accepted-fragment.xml"

FRONT_SHELL = (
    '<article xmlns:xlink="http://www.w3.org/1999/xlink" dtd-version="1.4">'
    "<front><journal-meta><journal-title-group><journal-title>J</journal-title></journal-title-group>"
    "<issn>0000-0000</issn><publisher><publisher-name>New Prairie Press</publisher-name></publisher>"
    "</journal-meta><article-meta><title-group><article-title>T</article-title></title-group>"
    "<pub-date><year>2026</year></pub-date><volume>1</volume>"
    "{payload}</article-meta></front><body><sec><title>t</title><p>x</p></sec></body></article>"
)
BODY_SHELL = (
    '<article xmlns:xlink="http://www.w3.org/1999/xlink" dtd-version="1.4">'
    "<front><journal-meta><journal-title-group><journal-title>J</journal-title></journal-title-group>"
    "<issn>0000-0000</issn><publisher><publisher-name>New Prairie Press</publisher-name></publisher>"
    "</journal-meta><article-meta><title-group><article-title>T</article-title></title-group>"
    "<pub-date><year>2026</year></pub-date><volume>1</volume></article-meta></front>"
    "<body><sec>{payload}</sec></body></article>"
)
BODY_TOP_SHELL = (
    '<article xmlns:xlink="http://www.w3.org/1999/xlink" dtd-version="1.4">'
    "<front><journal-meta><journal-title-group><journal-title>J</journal-title></journal-title-group>"
    "<issn>0000-0000</issn><publisher><publisher-name>New Prairie Press</publisher-name></publisher>"
    "</journal-meta><article-meta><title-group><article-title>T</article-title></title-group>"
    "<pub-date><year>2026</year></pub-date><volume>1</volume></article-meta></front>"
    "<body><sec><p>x</p></sec>{payload}</body></article>"
)
PARA_SHELL = BODY_SHELL.replace("<sec>{payload}</sec>", "<sec><p>{payload}</p></sec>")
BACK_SHELL = (
    '<article xmlns:xlink="http://www.w3.org/1999/xlink" dtd-version="1.4">'
    "<front><journal-meta><journal-title-group><journal-title>J</journal-title></journal-title-group>"
    "<issn>0000-0000</issn><publisher><publisher-name>New Prairie Press</publisher-name></publisher>"
    "</journal-meta><article-meta><title-group><article-title>T</article-title></title-group>"
    "<pub-date><year>2026</year></pub-date><volume>1</volume></article-meta></front>"
    "<body><sec><p>x</p></sec></body><back>{payload}</back></article>"
)

HISTORY_SHELL = FRONT_SHELL.replace(
    "<pub-date><year>2026</year></pub-date><volume>1</volume>{payload}",
    "<pub-date><year>2026</year></pub-date><volume>1</volume><history>{payload}</history>",
)
SUPP_SHELL = BACK_SHELL.replace(
    "<back>{payload}</back>",
    "<back><supplementary-materials>{payload}</supplementary-materials></back>",
)

# element -> (context shell, expected NOW against the accepted draft.2 bytes)
# "pass" = must validate; "defect" = must FAIL, registered in EXPECTED_CURRENT_DEFECTS
CASES = {
    "table-wrap": (BODY_SHELL, "pass"),
    "kwd-group": (FRONT_SHELL, "defect"),  # kwd/@specific-use illegal in JATS 1.4
    "funding-group": (FRONT_SHELL, "pass"),
    "date": (
        HISTORY_SHELL,
        "defect",
    ),  # golden child order year,month,dday violates JATS (day?, month?, year)
    "related-object": (BODY_SHELL, "pass"),  # legal in body/sec content
    "supplementary-material": (PARA_SHELL, "pass"),  # para-level position inside sec/p
}
# CONTROL: the SAME kwd-group with only the illegal attribute stripped MUST pass.
# This localizes the registered defect to the attribute (proof the intended
# #309 fix - kwd text - is schema-valid), independent of position or payload.
CORRECTED_CONTROLS = {
    "kwd-group (corrected copy)": ("kwd-group", FRONT_SHELL),
    "date (corrected copy)": ("date", HISTORY_SHELL),
}
EXPECTED_CURRENT_DEFECTS = {
    "date": (
        "accepted 0.1.0-draft.2 renders <date><year/><month/><day/></date>; JATS 1.4 "
        "date-model is (day?, month?, season|...) then year - child order violates the "
        "pinned target (found by this validation, 2026-11-28); folded into the #309 "
        "correction; corrected-copy control below proves position/payload are otherwise legal"
    ),
    "kwd-group": (
        'accepted 0.1.0-draft.2 emits <kwd specific-use="uri">; JATS 1.4 allows no '
        "specific-use on kwd - specification #308 / PR #309 corrects the owning lane; "
        "flip this case to pass in the re-pin PR after #309 merges"
    ),
}
# extra negatives: elements in contexts JATS forbids (schema must reject)
MISUSE_CASES = {
    "kwd-group in body": (BODY_SHELL, "kwd-group"),
    "table-wrap in front": (FRONT_SHELL, "table-wrap"),
}


def extract(frag: str, tag: str) -> str:
    m = re.search(rf"<{tag}\b.*?</{tag}>", frag, re.S)
    if not m:
        raise SystemExit(f"fragment does not contain <{tag}>")
    return m.group(0)


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    fragment_path = Path(argv[0]) if argv else FRAGMENT
    frag = fragment_path.read_text(encoding="utf-8")
    manifest = json.loads((DATA / "schema-manifest.json").read_text(encoding="utf-8"))
    for rel, pin in manifest["files"].items():
        actual = hashlib.sha256((DATA / "xsd" / rel).read_bytes()).hexdigest()
        if actual != pin["sha256"]:
            raise SystemExit(f"SCHEMA DRIFT: {rel}")
    import xmlschema  # dev dependency; module-level import kept lazy for stdlib-only checkouts

    xs = xmlschema.XMLSchema(str(XSD), base_url=str(XSD.parent))
    results, failures = {}, []
    for tag, (shell, expect) in CASES.items():
        payload = extract(frag, tag)
        doc = shell.format(payload=payload, payload_h="")
        ok = not list(xs.iter_errors(doc))
        results[tag] = "pass" if ok else "defect"
        if ok != (expect == "pass"):
            failures.append(f"{tag}: expected {expect}, validated={ok}")
    for name, (tag, shell) in CORRECTED_CONTROLS.items():
        payload = extract(frag, tag).replace(' specific-use="uri"', "")
        if tag == "date":  # reorder children to the JATS date-model: day, month, year

            def child(tag_name, text=payload):
                return re.search(rf"<{tag_name}>(\d+)</{tag_name}>", text)

            payload = (
                '<date date-type="data-creation">'
                + "".join(
                    f"<{c}>{child(c).group(1)}</{c}>"
                    for c in ("day", "month", "year")
                    if child(c)
                )
                + "</date>"
            )
        if list(xs.iter_errors(shell.format(payload=payload))):
            failures.append(
                f"control {name}: corrected copy still fails - "
                "the registered defect is not localized to the noted attribute/order"
            )
        results[name] = "pass(ok)"
    for name, (shell, tag) in MISUSE_CASES.items():
        payload = extract(frag, tag)
        if tag == "kwd-group":
            payload = payload.replace(' specific-use="uri"', "")
        doc = shell.format(payload=payload)
        if not list(xs.iter_errors(doc)):
            failures.append(f"negative '{name}' unexpectedly validated")
        results[name] = "rejected(ok)"
    for line in failures:
        print("MISMATCH:", line)
    status = "OK" if not failures else "FAILED"
    print(
        f"{status}: JATS 1.4 Archiving offline validation "
        f"({len(CASES)} context cases, {len(MISUSE_CASES)} misuse negatives)"
    )
    return 0 if not failures else 1


if __name__ == "__main__":
    raise SystemExit(main())
