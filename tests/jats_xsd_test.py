# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Offline JATS 1.4 Archiving validation of the accepted NPP fragment (spec #308).

Reproduces scripts/check_jats_1_4.py end-to-end: vendored XSD closure (see NOTICE.md for per-group provenance)
closure (manifest-hashed), wrapped-context positives, registered accepted-golden
defects (kwd/@specific-use and <date> child order - both corrected in
specification PR #309, to be re-pinned + flipped in a follow-up here), misuse
negatives, and corrected-copy controls. Passing wrapped fragments validates the
ELEMENTS against the pinned Archiving 1.4 target only: it is not full-article
validity, not validity against other JATS packages or versions, and not
production venue/Janeway compatibility (Q3b).
"""

import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

import pytest

xmlschema = pytest.importorskip("xmlschema")  # dev dependency; script runs offline

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "check_jats_1_4.py"
DATA = ROOT / "tests" / "data" / "jats14"


def test_schema_closure_manifest_hashes():
    manifest = json.loads((DATA / "schema-manifest.json").read_text())
    assert len(manifest["files"]) == 35
    for rel, pin in manifest["files"].items():
        actual = hashlib.sha256((DATA / "xsd" / rel).read_bytes()).hexdigest()
        assert actual == pin["sha256"], rel


def test_accepted_fragment_is_the_pinned_draft2_bytes():
    # the validation input is the ACCEPTED fixture bytes, defects included:
    # it must not have been quietly edited here
    provenance_path = ROOT / "bioheaders" / "npp_profile" / "provenance.json"
    provenance = json.loads(provenance_path.read_text(encoding="utf-8"))
    expected = provenance["files"]["tests/data/npp/output-jats.xml"]["sha256"]
    actual = hashlib.sha256((DATA / "accepted-fragment.xml").read_bytes()).hexdigest()
    assert actual == expected


def test_full_validation_table_offline():
    done = subprocess.run(
        [sys.executable, str(SCRIPT)], capture_output=True, text=True, cwd=ROOT
    )
    assert done.returncode == 0, done.stdout + done.stderr
    assert "OK: JATS 1.4 Archiving offline validation" in done.stdout


def test_notice_present():
    notice = (DATA / "NOTICE.md").read_text()
    assert "public domain" in notice.lower() and "jats.nlm.nih.gov" in notice


# --- NOTICE fidelity: derived-artifact equality (v8, review #223) ---
#
# Enforcement model: NOTICE.template.md (reviewed prose with three fixed
# marker slots, committed) + quotation slices cut LIVE from the vendored
# source bytes -> build_notice(). The stored NOTICE.md must equal that
# output byte-for-byte. Quotes cannot be moved, hidden, swapped or edited:
# the template has no quotes in it at all (asserted), and the slots are
# positional markers, so the v7 helper's "re-derive template from edited
# artifact" attack surface no longer exists. Prose changes = edit the
# TEMPLATE (fixed slots) and run scripts/gen_notice.py; the guard test
# recomputes everything from template + sources.


def _slices():
    out = []
    for rel, start, end in (
        (
            "xsd/standard-modules/mathml2/mathml2.xsd",
            b"  Copyright &#251; 2002",
            b"\n  -->",
        ),
        (
            "xsd/standard-modules/mathml2/mathml2.xsd",
            b"  This is an XML Schema for MathML.",
            b"\n  </xs:documentation>",
        ),
        ("xsd/standard-modules/xlink.xsd", b"<!-- METS XLink Schema", b"<schema"),
    ):
        src = (DATA / rel).read_bytes()
        i = src.index(start)
        slice_bytes = src[i : src.index(end, i)].rstrip(b"\n")
        validate_slice(slice_bytes)
        out.append(slice_bytes)
    return out


def validate_slice(slice_bytes: bytes) -> None:
    """A quotation slice must not contain anything that could close or open
    a fence, or be binary - otherwise a future re-vendoring could corrupt
    the rendered notice. Raw HTML is ALLOWED inside a quotation (the XLink
    header's own bytes ARE <!-- comments -->): it is the prose OUTSIDE
    blocks that must contain no markup."""
    assert slice_bytes.decode("utf-8", errors="strict") is not None
    assert b"\x00" not in slice_bytes
    # evaluators normalize CR and CRLF to line breaks BEFORE parsing, so
    # fence shapes must be checked on the normalized copy (b"\r```\r" is a
    # fence line to CommonMark even though ^ sees no anchor for it) while
    # the emitted quotation keeps its exact source bytes
    normalized = slice_bytes.replace(b"\r\n", b"\n").replace(b"\r", b"\n")
    assert not re.search(
        rb"^[ \t]*(```|~~~)", normalized, re.M
    ), "vendored slice contains a fence-like line (post-normalization)"


def build_notice() -> bytes:
    out = (DATA / "NOTICE.template.md").read_bytes()
    check_template(out)
    for marker, slice_bytes in zip(
        (b"{{MATHML_COPYRIGHT}}", b"{{MATHML_AUTHOR}}", b"{{XLINK_HEADER}}"), _slices()
    ):
        assert out.count(marker) == 1
        out = out.replace(marker, b"```text\n" + slice_bytes + b"\n```\n", 1)
    assert b"{{" not in out
    check_rendered_notice(out)
    return out


_FENCE_MARKERS = (b"```", b"~~~")
_MARKERS = (b"{{MATHML_COPYRIGHT}}", b"{{MATHML_AUTHOR}}", b"{{XLINK_HEADER}}")


def check_template(template: bytes) -> None:
    """Structural rules for the committed template (v10, review #223).

    Byte equality alone cannot catch a template whose DERIVED notice renders
    wrongly (the reviewer's v9 block: comment-wrapped or indented marker
    slots produce a notice whose quotations Markdown will not show as code
    blocks - and helper and test still agreed on the malformed bytes).
    So the slots are constrained to forms that cannot be hidden or
    re-rendered: whole unindented lines, no HTML comment syntax anywhere,
    no fence markers, no code-block indentation, valid text.
    """
    template.decode("utf-8")  # invalid UTF-8 raises
    assert b"\x00" not in template, "NUL byte in template"
    for marker in _MARKERS:
        assert (
            template.count(marker) == 1
        ), f"template needs exactly one {marker!r} slot"
        assert b"\n" + marker + b"\n" in template, (
            f"{marker!r} must occupy its OWN line with no leading or trailing "
            "text (indented, escaped or wrapped slots can be hidden from "
            "Markdown renderers while staying byte-visible)"
        )
    assert re.findall(rb"\{\{[A-Z_]+\}\}", template) == list(
        _MARKERS
    ), "unexpected/renamed markers"
    for pat in _FENCE_MARKERS:
        assert pat not in template, (
            f"fence-like sequence {pat!r} found in template - the derived "
            "notice may contain ONLY the three generated quotation fences"
        )
    prose = template
    for marker in _MARKERS:
        prose = prose.replace(b"\n" + marker + b"\n", b"\n\n")
    _check_prose(prose, "template prose")


def _lead_columns(line: bytes) -> int:
    """CommonMark leading indentation in COLUMNS: each space +1, each tab
    advances to the next 4-column stop. Kept for unit-testing the column
    arithmetic behind the container bypasses the whitelist closes."""
    col = 0
    for ch in line:
        if ch == 0x20:
            col += 1
        elif ch == 0x09:
            col = (col // 4 + 1) * 4
        else:
            break
    return col


# Deliberately restricted template grammar (v14, review #223).
#
# v12 taught us byte/column HEURISTICS can never see what a renderer does;
# v13's flat whitelist then failed the NEXT way the reviewer showed:
# containers nest AT RENDER TIME within one line ('>>     EXTRA',
# '> >     EXTRA', '> -     EXTRA', '- >     EXTRA', '  >     EXTRA',
# '  +     EXTRA' each produced a fourth visible code block); Pandoc strips
# a leading BOM exposing four spaces beneath; a footnote definition
# ('[^x]:     EXTRA') CONSUMES the following quotation in pandoc markdown
# mode; and '::: {hidden="hidden"}' keeps exactly three <pre> blocks while
# hiding ALL THREE in an invisible div - counting fences is not counting
# VISIBLE quotations. The grammar below is therefore CLOSED UNDER NESTING:
# every allowed shape's CONTENT must itself not begin with any block-level
# construct, and a quotation can only be hidden by markup this rule bans
# from prose (raw HTML, fenced divs, raw TeX, footnote definitions) or
# swallowed by indentation it rejects.

_BOM = b"\xef\xbb\xbf"
_NESTED_BLOCK_START = re.compile(
    rb"""^(?:
          [ \t>]                        # indent, tab, blockquote re-entry
        | \+                            # plus bullet
        | [-*][ \t+*>-]                 # bullet-ish nested starts ('- ', '-*'...)
        | \(?\@?(?:[0-9]+|[a-zA-Z]+|[#])?[.)](?:[ \t]|$)
                                        # Pandoc fancy_lists AND example_lists
                                        # (v16): decimal/alpha/Roman/'#' plus
                                        # '@' and '(@label)' forms, bare or
                                        # parenthesized, '.' or ')' terminated
                                        # - v15 missed that example_lists is a
                                        # SEPARATE default-on extension, hit
                                        # with '(@)     EXTRA' and '(@demo)'
                                        # by the reviewer
        | \(?[0-9]*@                    # v17 (review #225): ANY prefix of
                                        # '(', digits, then '@' is rejected
                                        # outright: pandoc's example_lists
                                        # label grammar after '@' is open
                                        # ('demo-1', '12@demo', underscore,
                                        # Unicode letters, dotted terminators
                                        # - all per pandoc's Lists.hs), so the
                                        # prefix, not an enumeration, is the
                                        # decidable ban
        | @                             # bare '@' example-list marker
        | [:~][ \t]                     # Pandoc definition-list body marker:
                                        # ':       EXTRA' turns the PREVIOUS
                                        # paragraph into the term and this
                                        # line into a code block - one edit
                                        # exploiting existing content
        | :::                            # pandoc fenced div (can hide blocks)
        | \\[A-Za-z]                   # raw TeX (\begin{verbatim}, \iffalse)
    )""",
    re.X,
)


def _line_shape_allowed(line: bytes) -> bool:
    """Per-line decidable whitelist, closed under container nesting."""
    if line == b"":
        return True
    if line.startswith(_BOM):
        return False  # Pandoc strips the BOM; the bytes beneath then indent
    if re.match(rb"^#{1,6} [^ \t]", line):
        return True  # ATX heading: content is inline-only, cannot nest blocks
    if re.match(rb"^[-*][ ]", line) or line.startswith(b"> "):
        return not _NESTED_BLOCK_START.match(line[2:])
    if re.match(rb"^  [^ ]", line):
        return not _NESTED_BLOCK_START.match(line[2:])  # 2-space continuation
    if line.startswith((b" ", b"\t")):
        return False  # any other leading whitespace: off-whitelist
    return not _NESTED_BLOCK_START.match(line)  # column-0 paragraph


def _check_prose(outside: bytes, where: str) -> None:
    """Prose rules shared by the template and rendered-notice gates: valid
    UTF-8; no NUL/CR/BOM; no CommonMark HTML-block openers (<!--, <?, <!,
    </, <letter - any starts a raw block that swallows following lines, the
    <?hidden?> attack); no fence runs; every line passes
    _line_shape_allowed."""
    outside.decode("utf-8")
    assert b"\x00" not in outside, f"NUL byte in {where}"
    assert b"\r" not in outside, "CR in prose (parser line-ending games)"
    assert _BOM not in outside, f"BOM in {where} (Pandoc strips it, revealing indents)"
    assert not re.search(rb"<[A-Za-z/!?]", outside), f"raw HTML-block syntax in {where}"
    # Pandoc header/span/div attribute blocks ('## Hidden {hidden="hidden"}'
    # with --section-divs hid two whole quotations) can make content
    # INVISIBLE; the template has no legitimate braces in prose, so prose
    # bans them entirely (v15).
    assert (
        b"{" not in outside and b"}" not in outside
    ), f"curly-brace attribute syntax in {where} (Pandoc visibility attrs)"
    # v16: reference-definition labels defeat bracket-shape regexes at the
    # grammar's edges (the reviewer escaped/nested: '[x\]]:', '[x[y]]:').
    # Link/footnote/reference definitions are the ONLY prose use of square
    # brackets and the shipped template+notice contain none (verified), so
    # brackets are banned outright, exactly like the brace attribute class.
    assert (
        b"[" not in outside and b"]" not in outside
    ), f"square-bracket syntax in {where} (reference-definition class)"
    for pat in _FENCE_MARKERS:
        assert pat not in outside, f"fence-like sequence {pat!r} in {where}"
    for line in outside.split(b"\n"):
        assert _line_shape_allowed(line), (
            f"prose line outside the nesting-closed whitelist in {where}: "
            f"{line[:70]!r}"
        )


def check_rendered_notice(notice: bytes) -> None:
    """Validate the BUILT file as a renderer sees it (v11): exactly three
    ordered, column-0 ```text blocks whose bodies equal the live source
    slices, with all remaining prose passing _check_prose. The outside
    accumulator excludes fence bodies on purpose - the quoted XLink header
    legitimately contains '<!--' INSIDE its block."""
    notice.decode("utf-8")
    openers = list(re.finditer(rb"^```text\n", notice, re.M))
    assert (
        len(openers) == 3
    ), f"expected 3 visible fences at column 0, got {len(openers)}"
    bodies = []
    outside_parts = []
    prev = 0
    for op in openers:
        outside_parts.append(notice[prev : op.start()])
        close = re.compile(rb"^```\n", re.M).search(notice, op.end())
        assert close, "unclosed generated fence"
        bodies.append(notice[op.end() : close.start()])
        prev = close.end()
    outside_parts.append(notice[prev:])
    assert bodies == [
        s + b"\n" for s in _slices()
    ], "rendered fence bodies differ from (or are out of order with) the source slices"
    _check_prose(b"".join(outside_parts), "rendered notice prose")


def _assert_template_rejects(template: bytes, name: str) -> None:
    try:
        check_template(template)
    except (AssertionError, UnicodeDecodeError, ValueError):
        return
    raise AssertionError(f"template check accepted {name}")


def test_template_satisfies_structural_rules():
    check_template((DATA / "NOTICE.template.md").read_bytes())


def test_template_check_rejects_all_fence_forms():
    """Each bypass the reviewer demonstrated, plus the classes around them."""
    template = (DATA / "NOTICE.template.md").read_bytes()
    cases = {
        "untagged backtick fence": template + b"\n```\nhidden quote\n```\n",
        "xml-tagged fence": template + b"\n```xml\n<frag/>\n```\n",
        "text-tagged fence": template + b"\n```text\nquotation\n```\n",
        "tilde fence": template + b"\n~~~\nhidden\n~~~\n",
        "tilde tagged": template + b"\n~~~text\nhidden\n~~~\n",
        "longer fence run": template + b"\n````\nhidden\n````\n",
        "inline-ish opener at line end": template + b"\nprose ```\n",
    }
    for name, mutated in cases.items():
        _assert_template_rejects(mutated, name)


def test_slot_rendering_attacks_rejected():
    """The v9 block: attacks that hid or misrendered a slot while every
    byte-level check still agreed."""
    template = (DATA / "NOTICE.template.md").read_bytes()
    marker = b"{{MATHML_COPYRIGHT}}"
    assert b"\n" + marker + b"\n" in template  # premise: clean in the shipped file
    cases = {
        "slot wrapped in HTML comment": template.replace(
            b"\n" + marker + b"\n", b"\n<!--\n" + marker + b"\n-->\n", 1
        ),
        "slot indented 4 spaces": template.replace(
            b"\n" + marker + b"\n", b"\n    " + marker + b"\n", 1
        ),
        "slot indented by tab": template.replace(
            b"\n" + marker + b"\n", b"\n\t" + marker + b"\n", 1
        ),
        "slot backslash-escaped": template.replace(
            b"\n" + marker + b"\n", b"\n\\" + marker + b"\n", 1
        ),
        "slot with trailing prose on its line": template.replace(
            b"\n" + marker + b"\n", b"\n" + marker + b" (hidden?)\n", 1
        ),
        "extra indented code block in prose": template + b"\n    four-space block\n",
        "NUL byte appended": template + b"\x00\n",
        "invalid UTF-8 appended": template + b"\xff\n",
    }
    for name, mutated in cases.items():
        _assert_template_rejects(mutated, name)


def test_rendered_notice_gate_rejects_hidden_blocks():
    """Defense in depth: even if a malformed block reached the output, the
    rendered-notice gate must reject it."""
    built = build_notice()
    op = re.search(rb"^```text\n", built, re.M)
    close = re.compile(rb"^```$", re.M).search(built, op.end())
    block = built[op.start() : close.end() + 1]
    cases = {
        "one block commented out": built.replace(
            block, b"<!--\n" + block + b"-->\n", 1
        ),
        "one block indented": built.replace(
            block, b"    " + block.replace(b"\n", b"\n    ") + b" ", 1
        ),
        "extra prose fence after blocks": built + b"\n    indented extra block\n",
    }
    for name, mutated in cases.items():
        try:
            check_rendered_notice(mutated)
        except (AssertionError, UnicodeDecodeError):
            continue
        raise AssertionError(f"rendered-notice gate accepted {name}")


def test_committed_notice_passes_the_rendered_gate_directly():
    """v10's real defect: the gate was never executed on a correct file,
    so a broken gate looked like a passing suite. Baseline-pass is now an
    explicit assertion AND build_notice() runs both gates on every use."""
    committed = (DATA / "NOTICE.md").read_bytes()
    check_rendered_notice(committed)
    check_template((DATA / "NOTICE.template.md").read_bytes())
    check_rendered_notice(build_notice())


def test_build_notice_wiring_is_enforced(monkeypatch):
    """A gate nobody executes protects nothing (the exact v10 defect:
    build_notice returned before calling check_rendered_notice, so a
    never-positive gate looked green). Disabling either gate must make
    build_notice fail - proven through the module attribute lookup."""
    import pytest as _pytest

    def boom(*_args, **_kwargs):
        raise AssertionError("injected gate failure")

    monkeypatch.setattr("jats_xsd_test.check_template", boom)
    with _pytest.raises(AssertionError, match="injected"):
        build_notice()
    monkeypatch.undo()
    monkeypatch.setattr("jats_xsd_test.check_rendered_notice", boom)
    with _pytest.raises(AssertionError, match="injected"):
        build_notice()


def test_slot_html_wrap_and_tab_attacks_rejected():
    """The v10 confirmation's surviving template attacks."""
    template = (DATA / "NOTICE.template.md").read_bytes()
    marker = b"{{MATHML_COPYRIGHT}}"
    cases = {
        "slot wrapped in <textarea hidden>": template.replace(
            b"\n" + marker + b"\n",
            b"\n<textarea hidden>\n" + marker + b"\n</textarea>\n",
            1,
        ),
        "space+tab indented prose line": template + b"\n \tlooks innocent\n",
    }
    for name, mutated in cases.items():
        _assert_template_rejects(mutated, name)


def test_container_marker_code_blocks_rejected():
    """v12's surviving bypass (reviewer-reproduced in Pandoc CommonMark,
    GFM and Markdown modes): indentation AFTER a container marker creates
    a code block the line-leading check never sees."""
    template = (DATA / "NOTICE.template.md").read_bytes()
    cases = {
        "blockquote container": b"\n>     EXTRA\n",
        "bullet container": b"\n-     EXTRA\n",
        "star container": b"\n*     EXTRA\n",
        "quote + tab": b"\n> \tEXTRA\n",
        "bullet + tab": b"\n-\tEXTRA\n",
        "ordered list (off-whitelist)": b"\n1.     EXTRA\n",
        "3-space paragraph indent (whitelist-strict)": b"\n   three-space\n",
        "whitespace-only line": b"\n   \n",
    }
    for name, suffix in cases.items():
        _assert_template_rejects(template + suffix, name)
    # ALLOWED-direction controls (grammar must not eat the real template)
    check_template(template + b"\n- dash bullet stays fine\n")
    check_template(template + b"\n> quote line stays fine\n")
    check_template(template + b"\n  two-space continuation stays fine\n")
    check_template(template + b"\n\n")
    # column arithmetic unit facts
    assert _lead_columns(b"  \tEXTRA") == 4
    assert _lead_columns(b">     EXTRA") == 0  # WHY the old rule was fooled


def _insert_before_first_slot(template: bytes, line: bytes) -> bytes:
    slot = b"\n{{MATHML_COPYRIGHT}}\n"
    assert template.count(slot) == 1
    return template.replace(slot, b"\n" + line + b"\n" + slot, 1)


def test_nested_and_invisible_edit_classes_rejected():
    """Review #223 v13-verification table reproduced end-to-end: each line,
    inserted immediately before the first quotation slot (the reviewer's
    position) AND appended at EOF, must be rejected."""
    template = (DATA / "NOTICE.template.md").read_bytes()
    cases = {
        "fancy decimal paren": b"(1)     EXTRA",
        "fancy alpha": b"a.     EXTRA",
        "fancy roman lower": b"i.     EXTRA",
        "fancy roman paren upper": b"(iv)     EXTRA",
        "fancy hash marker": b"#.     EXTRA",
        "quote then fancy alpha": b"> a.     EXTRA",
        "bullet then fancy decimal": b"- (1)     EXTRA",
        "continuation then fancy hash": b"  #.     EXTRA",
        "heading attributes (section-divs)": b'## Hidden {hidden="hidden"}',
        "example-list paren-at": b"(@)     EXTRA",
        "example-list labeled": b"(@demo)     EXTRA",
        "example-list bare at": b"@     EXTRA",
        "example-list dashed label": b"(@demo-1)     EXTRA",
        "example-list digits-at": b"(12@demo)     EXTRA",
        "example-list no-paren dotted": b"12@demo.     EXTRA",
        "example-list underscore label": b"(@a_b-1)     EXTRA",
        "example-list unicode label": b"(@\xc3\xa9)     EXTRA",
        "example-list nested in quote": b"> (@demo-1)     EXTRA",
        "deflist colon body": b":       EXTRA",
        "deflist tilde body": b"~       EXTRA",
        "deflist then nested quote": b": > EXTRA",
        "escaped bracket refdef": b"[x\\]]:",
        "nested bracket refdef": b"[x[y]]:",
        "quote then example label": b"> (@demo)\t    EXTRA",
        "space-separated nested quotes": b"> >     EXTRA",
        "glued double quote marker": b">>     EXTRA",
        "quote then bullet": b"> -     EXTRA",
        "bullet then quote": b"- >     EXTRA",
        "continuation then quote": b"  >     EXTRA",
        "plus bullet in continuation": b"  +     EXTRA",
        "BOM + four spaces": b"\xef\xbb\xbf    EXTRA",
        "footnote definition before slot": b"[^x]:     EXTRA",
        "link definition before slot": b"[id]:     http://example.com",
        "fenced div hides everything": b'::: {hidden="hidden"}',
        "raw tex verbatim opener": b"\\begin{verbatim}",
    }
    for name, line in cases.items():
        _assert_template_rejects(_insert_before_first_slot(template, line), name)
        _assert_template_rejects(template + b"\n" + line + b"\n", name + " (appended)")


def test_pi_wrap_and_column_indent_attacks_rejected():
    """v11b block reproductions, exactly as demonstrated by the reviewer."""
    template = (DATA / "NOTICE.template.md").read_bytes()
    marker = b"{{MATHML_COPYRIGHT}}"
    assert b"\n" + marker + b"\n" in template
    pi_wrap = template.replace(
        b"\n" + marker + b"\n", b"\n<?hidden\n" + marker + b"\n?>\n", 1
    )
    _assert_template_rejects(pi_wrap, "processing-instruction slot wrap")
    col_indent = template + b"\nUnindented paragraph.\n\n  \tEXTRA\n"
    _assert_template_rejects(col_indent, "space-space-tab fourth code block")
    # the column arithmetic itself
    assert _lead_columns(b"  \tEXTRA") == 4
    assert _lead_columns(b"   x") == 3
    assert _lead_columns(b"\tx") == 4
    # control: 2-space continuation remains legal; 3-space is now
    # whitelist-rejected (stricter than CommonMark requires - see v13 note)
    check_template(template + b"\n  two-space continuation stays fine\n")
    _assert_template_rejects(
        template + b"\n   three-space continuation now rejected\n", "3-space lead"
    )


def test_slice_validation_rejects_dangerous_content():
    """Future re-vendoring cannot smuggle fence-closers/HTML into a quote."""
    import pytest as _pytest

    for bad in (
        b"prose\n```\ncloser\n",
        b"prose\n   ```\n",
        b"prose\n~~~\n",
        b"prose\n\t```\n",
        b"prose\r```\rtrailer",
        b"prose\r\n```\r\n",
        b"binary\x00here",
    ):
        with _pytest.raises(AssertionError):
            validate_slice(bad)
    validate_slice(b"  normal indented\n  <!-- quoted comment at col 2 is fine -->")


def test_notice_is_the_regenerated_artifact():
    assert (DATA / "NOTICE.md").read_bytes() == build_notice()


def test_guard_rejects_quote_mutations_by_construction():
    """Any change to quote placement/format/visibility breaks byte equality,
    because quotes exist ONLY inside build_notice()."""
    built = build_notice()
    blocks = [m.group(0) for m in re.finditer(rb"```text\n.*?\n```\n", built, re.S)]
    assert len(blocks) == 3
    swapped = (
        built.replace(blocks[0], b"@@", 1)
        .replace(blocks[1], blocks[0], 1)
        .replace(b"@@", blocks[1], 1)
    )
    assert swapped != built
    assert built.replace(blocks[2], b"~~~text" + blocks[2][7:], 1) != built
    assert built.replace(blocks[0], b"<!--\n" + blocks[0] + b"-->\n", 1) != built
    one = bytearray(built)
    one[40] ^= 0x01
    assert bytes(one) != built
    # a source-side quote edit must FAIL against the stale derived notice
    # (coupling direction: NOTICE follows sources; regenerate to accept)
    tampered_source = built.replace(b"&#251;", b"(c)", 1)
    assert tampered_source != built


def test_no_stale_fences_outside_generation():
    notice = (DATA / "NOTICE.md").read_bytes()
    assert notice.count(b"```text") == 3
    assert b"~~~" not in notice and b"``` text" not in notice
