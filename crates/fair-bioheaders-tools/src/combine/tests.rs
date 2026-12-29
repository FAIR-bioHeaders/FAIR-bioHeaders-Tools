// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use std::cell::RefCell;

thread_local! {
    static BETWEEN: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
}

/// Runs the test's hook between the two reads of the sequence.
pub(super) fn between_passes() {
    BETWEEN.with(|hook| {
        if let Some(f) = hook.borrow_mut().as_mut() {
            f();
        }
    });
}

fn record(engine: &Engine) -> Value {
    let example =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/example.fhr.fasta");
    engine
        .read_metadata(Container::Fasta, &std::fs::read(example).unwrap())
        .unwrap()
}

/// The pass-2 check relies on one property of std's `DefaultHasher`
/// (whose algorithm std leaves unspecified): with the same keys, the
/// digest of a byte stream does not depend on how the stream is split
/// into writes. The strip stage may hand the two passes different
/// chunks, so this canary fails if a std change ever breaks it.
#[test]
fn digest_is_chunk_boundary_invariant() {
    use std::hash::{BuildHasher, Hasher};
    let keys = std::collections::hash_map::RandomState::new();
    let data: Vec<u8> = (0..20_000u32).map(|i| (i * 31 % 251) as u8).collect();
    let digest = |size: usize| {
        let mut h = keys.build_hasher();
        for chunk in data.chunks(size) {
            h.write(chunk);
        }
        h.finish()
    };
    let whole = digest(data.len());
    for size in [1, 2, 3, 7, 8, 9, 63, 64, 65, 4096, 19_999] {
        assert_eq!(digest(size), whole, "chunks of {size}");
    }
    // Irregular splits too.
    let mut h = keys.build_hasher();
    let (mut at, mut step) = (0, 1);
    while at < data.len() {
        let end = (at + step).min(data.len());
        h.write(&data[at..end]);
        at = end;
        step = step * 3 % 97 + 1;
    }
    assert_eq!(h.finish(), whole);
    // A one-byte change changes it.
    let mut changed = data.clone();
    changed[10_000] ^= 1;
    let mut h = keys.build_hasher();
    h.write(&changed);
    assert_ne!(h.finish(), whole);
}

/// The sequence is read twice; when it changes between the reads, the
/// checksum from the first read would not match the bytes the second
/// read writes, so combine fails and leaves the output untouched.
#[test]
fn input_changed_between_passes_is_refused() {
    let engine = Engine::new().unwrap();
    let record = record(&engine);
    let dir = std::env::temp_dir().join(format!("fh-combine-unit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sequence = dir.join("seq.fasta");
    let out = dir.join("out.fasta");
    let run = |change: Option<&'static [u8]>| {
        std::fs::write(&sequence, b">s\nACGT\n").unwrap();
        let target = sequence.clone();
        BETWEEN.with(|hook| {
            *hook.borrow_mut() = change.map(|bytes| {
                Box::new(move || std::fs::write(&target, bytes).unwrap()) as Box<dyn FnMut()>
            });
        });
        let result = engine.combine_path(&record, &sequence, Container::Fasta, &out, &[]);
        BETWEEN.with(|hook| *hook.borrow_mut() = None);
        result
    };
    // Unchanged (rewritten with the same bytes): accepted.
    let summary = run(Some(b">s\nACGT\n")).unwrap();
    let expected = engine
        .combine_value(&record, b">s\nACGT\n", Container::Fasta)
        .unwrap();
    assert_eq!(summary.checksum, expected.checksum);
    assert_eq!(std::fs::read(&out).unwrap(), expected.output);
    // Changed, same length or not: refused, output and directory as before.
    for changed in [&b">s\nACGA\n"[..], b">s\nACGTT\n", b">s\n"] {
        let changed: &'static [u8] = changed;
        match run(Some(changed)) {
            Err(CombineError::Engine(EngineError::InvalidArgument { message })) => {
                assert!(message.contains("changed while combining"), "{message}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read(&out).unwrap(), expected.output);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["out.fasta", "seq.fasta"]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn gzip(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// `record` with `key` set to `value` (last).
fn with(record: &Value, key: &str, value: Value) -> Value {
    let Value::Object(items) = record else {
        unreachable!()
    };
    let mut items = items.clone();
    items.push((key.to_owned(), value));
    Value::Object(items)
}

fn bgzf(data: &[u8], block: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for piece in data.chunks(block).chain(std::iter::once(&[][..])) {
        out.extend_from_slice(&gzip(piece));
    }
    out
}

fn fhgff3_record(engine: &Engine) -> Value {
    let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/r4-current/fhgff3/annotation.fhgff3.gff3");
    engine
        .read_metadata(Container::Gff3, &std::fs::read(example).unwrap())
        .unwrap()
}

/// `input` plain, gzip and BGZF (blocks of 65,280 and of 1,000 bytes).
fn transports(input: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("plain", input.to_vec()),
        ("gzip", gzip(input)),
        ("bgzf", bgzf(input, 65_280)),
        ("small blocks", bgzf(input, 1_000)),
    ]
}

fn outcome(result: Result<Combined, CombineError>) -> String {
    match result {
        Ok(c) => format!("written {} {}", c.checksum, c.output.len()),
        Err(CombineError::Rejected(d)) => format!("rejected {}", d.code),
        Err(CombineError::OutOfMemory(m)) => format!("out of memory: {m}"),
        Err(CombineError::Engine(e)) => format!("failed {e}"),
    }
}

/// The payload's line 1 judged as it passes ([`LeadCheck`]) is
/// [`split_lead`]'s verdict, and its length the plain input's count
/// ([`Engine::lead_room`]), however the bytes are split.
#[test]
fn the_lead_check_is_split_lead_s_verdict_however_split() {
    let lines: &[&[u8]] = &[
        b"##gff-version 3",
        b"##gff-version 3.1.26",
        b"##gff-version 3.1.26 \t ",
        b"##gff-version 3 \t",
        b"##gff-version 3.1",
        b"##gff-version 3.1.",
        b"##gff-version 3.",
        b"##gff-version 3..1",
        b"##gff-version 3.a.1",
        b"##gff-version 3.1.2.3",
        b"##gff-version 3.1.2x",
        b"##gff-version 3 x",
        b"##gff-version 31",
        b"##gff-version 3\x0b",
        b" ##gff-version 3",
        b"##gff-version",
        b"##gff-version 2",
        b"#gff-version 3",
        b"chr1\t.\tgene",
        b"",
    ];
    let ends: &[&[u8]] = &[
        b"",
        b"\n",
        b"\r",
        b"\r\n",
        b"\nchr1\n",
        b"\r\nchr1\r\n",
        b"\rx",
    ];
    let mut checked = 0;
    for line in lines {
        for end in ends {
            let body = [*line, *end].concat();
            let expected = split_lead(&body).is_ok();
            let length = memchr::memchr2(b'\n', b'\r', &body).map_or(body.len(), |i| i + 1);
            for size in 1..=body.len().max(1) {
                let mut lead = LeadCheck::default();
                for piece in body.chunks(size) {
                    lead.feed(piece);
                }
                lead.feed(&[]);
                assert_eq!(lead.is_version_line(), expected, "{body:?} in {size}s");
                assert_eq!(lead.length, length, "{body:?} in {size}s");
                checked += 1;
            }
        }
    }
    assert!(checked > 1_000, "{checked}");
}

/// Spec 017 T087 (Tools#314): the dry run measures what the strip
/// gives (the payload's size, the header block's, the lead's), plain,
/// gzip and BGZF.
#[test]
fn the_dry_run_measures_what_the_strip_gives() {
    let engine = Engine::new().unwrap();
    let fhr = record(&engine);
    let fhgff3 = fhgff3_record(&engine);
    let annotation = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/r4-current/fhgff3/annotation.fhgff3.gff3"),
    )
    .unwrap();
    let mut long_lead = b"##gff-version 3".to_vec();
    long_lead.resize(200_000, b' ');
    long_lead.extend_from_slice(b"\r\nchr1\t.\tgene\n");
    let example = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/example.fhr.fasta"),
    )
    .unwrap();
    for (what, record, container, input) in [
        ("fasta with a header", &fhr, Container::Fasta, example),
        ("fasta", &fhr, Container::Fasta, b">s\nACGT\n".to_vec()),
        ("gff3 with a header", &fhgff3, Container::Gff3, annotation),
        ("gff3, a long lead", &fhgff3, Container::Gff3, long_lead),
    ] {
        let (payload, summary) = engine.strip_bytes(container, &input).unwrap();
        let lead = if container == Container::Gff3 {
            memchr::memchr2(b'\n', b'\r', &payload).map_or(payload.len(), |i| i + 1)
        } else {
            0
        };
        let stamp = Stamp::new(&engine, record, container).unwrap();
        for (variant, sequence) in transports(&input) {
            let measured = engine
                .measure_sequence(&stamp, &sequence, &Ok(Vec::new()))
                .unwrap();
            assert_eq!(
                measured,
                Measured {
                    payload: payload.len(),
                    header: summary.header_bytes as usize,
                    first_line: lead,
                },
                "{what} {variant}"
            );
        }
    }
}

/// Spec 017 T087 (Tools#314): a sequence's rejection, a GFF3 line 1
/// that is no version line and a header that cannot be written come
/// before the output buffer is reserved, plain, gzip and BGZF: with
/// the buffer's allocation failing, the answer is the one memory
/// enough gives, not `OutOfMemory`. Before, a gzip sequence was
/// inflated whole and the buffer reserved before anything was framed.
#[test]
fn a_rejection_comes_before_the_output_is_reserved() {
    // The record nested past the writer's depth needs a big stack in a
    // debug build.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(a_rejection_comes_before_the_output_is_reserved_on_a_big_stack)
        .unwrap()
        .join()
        .unwrap();
}

fn a_rejection_comes_before_the_output_is_reserved_on_a_big_stack() {
    let engine = Engine::new().unwrap();
    let fhr = record(&engine);
    let fhgff3 = fhgff3_record(&engine);
    let mut deep = Value::Null;
    for _ in 0..serialize::MAX_DEPTH + 5 {
        deep = Value::Array(vec![deep]);
    }
    let deep = with(&fhr, "deep", deep);
    let mut body = Vec::new();
    while body.len() < 1 << 20 {
        body.extend_from_slice(b"ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGT\n");
    }
    let limit = format!(";~a: {}\n>s\n", "x".repeat(1_100_000));
    // (what, record, container, the sequence's first bytes, outcome).
    type Case<'a> = (&'a str, &'a Value, Container, &'a [u8], &'a str);
    let cases: [Case; 7] = [
        (
            "a BOM",
            &fhr,
            Container::Fasta,
            b"\xef\xbb\xbf>s\n",
            "rejected R7.byte-order-mark",
        ),
        (
            "a late header line",
            &fhr,
            Container::Fasta,
            b">s\nACGT\n;~late: 1\n",
            "rejected R10.late-header",
        ),
        (
            "a GFF3 header before its version line",
            &fhgff3,
            Container::Gff3,
            b"#~a: 1\n",
            "rejected G1.header-before-version-line",
        ),
        (
            "a header over its limit",
            &fhr,
            Container::Fasta,
            limit.as_bytes(),
            "rejected LIMIT.header-bytes",
        ),
        (
            "a GFF3 line 1 that is no version line",
            &fhgff3,
            Container::Gff3,
            b"chr1\t.\tgene\n",
            "rejected G1.bad-version-line",
        ),
        (
            "a header the writer refuses",
            &deep,
            Container::Fasta,
            b">s\n",
            "rejected LIMIT.yaml-depth",
        ),
        (
            "a clean sequence",
            &fhr,
            Container::Fasta,
            b">s\n",
            "out of memory",
        ),
    ];
    for (what, record, container, head, expected) in cases {
        let input = [head, &body[..]].concat();
        let mut late = input.clone();
        late.extend_from_slice(b";~late: 1\n");
        for (variant, sequence) in transports(&input) {
            let single = outcome(engine.combine_value(record, &sequence, container));
            let failing = outcome(engine.combine_value_failing(record, &sequence, container, true));
            assert!(failing.starts_with(expected), "{what} {variant}: {failing}");
            if expected.starts_with("rejected") {
                assert_eq!(failing, single, "{what} {variant}");
            } else {
                assert!(single.starts_with("written"), "{what} {variant}: {single}");
                assert!(
                    failing.contains("memory ran out holding the combined output in memory"),
                    "{failing}"
                );
            }
        }
    }
    // Review of #328: a GFF3 payload that is one version line with no
    // line end passes the strip and the lead check, and the single pass
    // rejects it when the header is stamped onto that line: the dry run
    // gives that rejection before the buffer, the same one.
    for line in [
        &b"##gff-version 3"[..],
        b"##gff-version 3.1.26",
        b"##gff-version 3 \t",
    ] {
        let mut variants = transports(line);
        variants.push(("members of 4 bytes", bgzf(line, 4)));
        for (variant, sequence) in variants {
            let single = outcome(engine.combine_value(&fhgff3, &sequence, Container::Gff3));
            let failing =
                outcome(engine.combine_value_failing(&fhgff3, &sequence, Container::Gff3, true));
            assert_eq!(single, "rejected G1.bad-version-line", "{line:?} {variant}");
            assert_eq!(failing, single, "{line:?} {variant}");
            // The diagnostic itself (message, line) is the single pass's.
            let full = |fail| match engine.combine_value_failing(
                &fhgff3,
                &sequence,
                Container::Gff3,
                fail,
            ) {
                Err(CombineError::Rejected(d)) => format!("{d:?}"),
                other => panic!("{other:?}"),
            };
            assert_eq!(full(true), full(false), "{line:?} {variant}");
        }
    }
    // Compressed transport checks keep their verdicts: a truncated
    // stream and trailing garbage, with the buffer failing or not.
    let gz = gzip(&[&b">s\n"[..], &body].concat());
    for (what, sequence, code) in [
        (
            "truncated",
            gz[..gz.len() - 3].to_vec(),
            "rejected R1.gzip-truncated",
        ),
        (
            "cut in its data",
            gz[..gz.len() / 2].to_vec(),
            "rejected R1.gzip-truncated",
        ),
        (
            "trailing garbage",
            [&gz[..], b"junk"].concat(),
            "rejected R1.gzip-trailing-data",
        ),
    ] {
        let single = outcome(engine.combine_value(&fhr, &sequence, Container::Fasta));
        let failing =
            outcome(engine.combine_value_failing(&fhr, &sequence, Container::Fasta, true));
        assert_eq!(single, code, "{what}");
        assert_eq!(failing, code, "{what}");
    }
}

/// Review of #313 (m1): GFF3's line 1 grows by doubling capped at what
/// is kept, so in a gzip input its peak is never past twice the cap; a
/// plain input's arrives in one piece. Both are charged what main
/// charged (twice line 1, the cap for gzip).
#[test]
fn gff3_line_one_room_is_at_most_twice_the_cap() {
    let engine = Engine::new().unwrap();
    let cap = engine.size_limit(LimitKind::HeaderBytes) + 2;
    let short = b"##gff-version 3\nchr1\t.\tgene\n";
    assert_eq!(engine.framer_room(Kind::Gff3, short), 2 * 16);
    let mut long = b"##gff-version 3".to_vec();
    long.resize(3 << 20, b'A');
    assert_eq!(engine.framer_room(Kind::Gff3, &long), 2 * cap);
    assert_eq!(
        engine.framer_room(Kind::Gff3, &gzip(&long)),
        3 * cap + 2 * cap
    );
}

/// Review of #305 (round 3, L-1): a FASTA whose first line is neither
/// `;` nor `>` keeps the framer's header phase open, so the `;~` lines
/// after it are header lines and are estimated as such.
#[test]
fn fasta_header_estimate_reads_past_a_stray_first_line() {
    let header = ";~a: 1\n;~b: [1, 2]\n";
    let plain = format!("{header}>s\nACGT\n");
    let junk = format!("ACGT junk first line\n{header}>s\nACGT\n");
    let (bytes, nodes, _) = header_estimate(Kind::Fasta, plain.as_bytes(), 1 << 20, 1000);
    assert_eq!(bytes, header.len());
    assert!(nodes > 0);
    assert_eq!(
        header_estimate(Kind::Fasta, junk.as_bytes(), 1 << 20, 1000),
        (bytes, nodes, 0)
    );
    // The same, inflated.
    assert_eq!(
        inflated_header_estimate(Kind::Fasta, &gzip(junk.as_bytes()), 1 << 20, 1000).unwrap(),
        (bytes, nodes, 0)
    );
    // The framer agrees: the stray line is data, the rest the header.
    let engine = Engine::new().unwrap();
    let (payload, _) = engine
        .strip_bytes(Container::Fasta, junk.as_bytes())
        .unwrap();
    assert_eq!(payload, b"ACGT junk first line\n>s\nACGT\n");
    // A `>` line still ends it.
    let late = format!(">s\nACGT\n{header}");
    assert_eq!(
        header_estimate(Kind::Fasta, late.as_bytes(), 1 << 20, 1000),
        (0, 0, 0)
    );
}

/// Review of #315 (L2): only an anchor and an alias where tokens start
/// charge the node limit; a `*` or `&` in prose does not, and a header's
/// anchor and alias may be on different lines.
#[test]
fn only_anchors_with_aliases_charge_the_limit() {
    let limit = 20_000;
    for prose in [
        "description: grown in *E. coli*, see *notes*\n",
        "a: x * y\nb: [p & q, 1]\n",
        "a: '&x'\nb: s*x\n",
        "a: & x\nb: * x\n",
    ] {
        assert!(text_estimate(prose.as_bytes(), limit).0 < 100, "{prose}");
    }
    for aliased in [
        "a: &x [1]\nb: *x\n",
        "a: !t &x 1\nb: [*x, *x]\n",
        "- &x 1\n- *x\n",
    ] {
        assert_eq!(
            text_estimate(aliased.as_bytes(), limit).0,
            limit,
            "{aliased}"
        );
    }
    let star = b";~description: *E. coli*\n;~genome: g\n>s\nACGT\n";
    assert!(header_estimate(Kind::Fasta, star, 1 << 20, limit).1 < 100);
    let split = b";~a: &x [1]\n;~genome: g\n;~b: *x\n>s\nACGT\n";
    assert_eq!(header_estimate(Kind::Fasta, split, 1 << 20, limit).1, limit);
}

/// Review of #305 (round 3, M-1): gzip metadata is measured by its
/// decompressed text, not its compressed bytes: the size, the nodes,
/// and an alias only when the text has one (a `*` byte in the
/// compressed stream is not one).
#[test]
fn gzip_metadata_is_measured_decompressed() {
    let mut text = String::from("{");
    for i in 0..20_000 {
        text.push_str(&format!("\"k{i}\":{{\"a\":[1,2]}},"));
    }
    text.push_str("\"z\":0}");
    let limit = 1 << 30;
    let compressed = gzip(text.as_bytes());
    assert!(compressed.len() * 5 < text.len());
    assert_eq!(
        inflated_estimate(&compressed, limit, usize::MAX).unwrap(),
        (text.len(), text_estimate(text.as_bytes(), usize::MAX).0, 0)
    );
    // A `*` among the compressed bytes alone does not charge the limit.
    let mut seed = 0u32;
    let found = (0..2000).find_map(|_| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let small = format!("{{\"a\": \"{seed:x}{seed:o}\", \"b\": [1, 2, 3]}}");
        let z = gzip(small.as_bytes());
        z[10..].contains(&b'*').then_some((small, z))
    });
    let (small, z) = found.expect("some stream has a `*` byte");
    assert!(!small.contains('*'));
    assert_eq!(
        inflated_estimate(&z, limit, 20_000).unwrap().1,
        text_estimate(small.as_bytes(), 20_000).0
    );
    assert!(inflated_estimate(&z, limit, 20_000).unwrap().1 < 20_000);
    // An alias in the text does.
    let alias = "a: &x [1]\nb: *x\n";
    assert_eq!(
        inflated_estimate(&gzip(alias.as_bytes()), limit, 777)
            .unwrap()
            .1,
        777
    );
    // Counting stops past the limit.
    let (seen, _, _) = inflated_estimate(&compressed, 1000, usize::MAX).unwrap();
    assert!(seen > 1000 && seen < text.len(), "{seen}");
}

/// Review of #305 (round 3): a number with an exponent is checked in
/// exact positional notation, so it is charged for the digits its
/// exponent expands to, from the text and from the record alike.
#[test]
fn exponents_are_charged_for_their_expansion() {
    let text = b"{\"x\": [1.5e300, 2E-12, 3e+7, 1e99999, 7, \"e5\", 0x1e5, 1.e+20, -.5E3]}";
    // Each exponent plus its mantissa digits: 302 + 13 + 8; past the
    // cutoff, in quotes and in hex nothing; `1.e+20` and `-.5E3`
    // (review of #308) 21 + 4.
    let want = 302 + 13 + 8 + 21 + 4;
    assert_eq!(text_estimate(text, 1000).1, want);
    // Split anywhere, the same.
    for at in 0..text.len() {
        let mut count = NodeCount::default();
        count.feed(&text[..at]);
        count.feed(&text[at..]);
        assert_eq!(count.expansion(1000), want, "{at}");
    }
    // Ending in an exponent; a block sequence item; a key.
    assert_eq!(text_estimate(b"x: 1e30", 1000).1, 31);
    assert_eq!(text_estimate(b"x:\n- 1e30\n- -1e-40\n", 1000).1, 72);
    assert_eq!(text_estimate(b"{1e30: a}", 1000).1, 31);
    // Review of #308: text that is not a number where a value starts
    // costs nothing: in a quoted scalar, a comment, a longer token, a
    // plain scalar's later words, a hex digest.
    for text in [
        &b"name: \"1e999x1e999x1e999x\"\n"[..],
        b"name: '1e999 1e999'\n",
        b"# 1e999 1e999 1e999\nx: 1\n",
        b"x: 1 # 1e999\n",
        b"name: 1e999x\n",
        b"name: a 1e999 1e999\n",
        b"- name: 2e7d2c03a9507ae265ecf5b5356885a53393a2029d241394997265a1a25aefc6\n",
    ] {
        assert_eq!(
            text_estimate(text, 1000).1,
            0,
            "{}",
            String::from_utf8_lossy(text)
        );
    }
    // At most 1,000 digits per node: many numbers past the node limit
    // are charged as the limit's worth.
    let many = format!("[{}1]", "1e999,".repeat(100_000));
    let (nodes, expansion) = text_estimate(many.as_bytes(), 20_000);
    assert_eq!(nodes, 20_000);
    assert_eq!(expansion, 20_000 * 1000);
    let engine = Engine::new().unwrap();
    let record = engine
        .read_metadata(
            Container::MetadataJson,
            br#"{"x": [1.5e300, 2E-12, 3e+7, 7, 123e-1100]}"#,
        )
        .unwrap();
    let (_, expansion) = count_nodes(&record);
    // `1.5e300` is held as 15e299, `2E-12` has 11 zeros after its
    // point; past the cutoff nothing.
    assert_eq!(expansion, 299 + 11 + 7);
    // F14 (spec 021): a number written out at exactly 1,000 digits.
    let edge = |text: &str| Value::Number(crate::value::Number::parse_json(text).unwrap());
    for (text, zeros) in [
        ("9e999", 999),
        ("8e999", 999),
        ("-9.9e998", 997),
        ("9e998", 998),
        ("-8e999", 999),
        ("9.99e997", 995),
        ("9e-1000", 999),
        ("-9e-999", 998),
    ] {
        assert_eq!(count_nodes(&edge(text)), (1, zeros), "{text}");
    }
    // A record's text holds each number as it is written out, a long
    // mantissa included.
    let digits = "7".repeat(900);
    for text in ["9e999", "1e-1000", "7", &digits, &format!("0.{digits}")] {
        let value = edge(text);
        let Value::Number(n) = &value else {
            unreachable!()
        };
        assert!(record_size(&value).1 >= n.json_text().len(), "{text}");
    }
    // Re-review of #308 (N-2): the cutoff allows for normalization,
    // which moves the exponent by up to the mantissa's digits:
    // `10000e-1004` is held as 1e-1000 and expanded, so it is charged;
    // `1e-1002` is past the cutoff by more than its one digit.
    assert_eq!(text_estimate(b"[10000e-1004]", 1000).1, 1000);
    assert_eq!(text_estimate(b"x: 10000.0e-1004\n", 1000).1, 1000);
    assert_eq!(text_estimate(b"[1e-1002]", 1000).1, 0);
    assert_eq!(text_estimate(b"[1e1002]", 1000).1, 0);
    // The text's charge is never below what the number is expanded to
    // (these are R13 rejections as records, but expanded before that).
    for number in [
        "10000e-1004",
        "10000.0e-1004",
        "1.0000e-996",
        "123.456e-997",
        "0.001e-998",
        "1e-1000",
        "1e-1001",
        "12345e-1003",
        "100e996",
        "1e999",
        "1.5e300",
        "-25.00e-1001",
        // Where the old count of a mantissa's digits was one too many.
        "9e999",
        "8e999",
        "-9.9e998",
        "9e998",
        "-8e999",
        "9.99e997",
        "9e-1000",
        "-9e-999",
    ] {
        let text = format!("[{number}]");
        let held = crate::value::Number::parse_json(number)
            .unwrap()
            .canonical_zeros();
        let charged = text_estimate(text.as_bytes(), 1000).1;
        assert!(charged >= held, "{number}: {charged} < {held}");
    }
}

/// Review of #308 (L-C): a line of Python whitespace (a vertical tab)
/// is blank to the framer, so the GFA header after it is estimated;
/// and a scan that does not end within its bound charges the limits.
#[test]
fn header_scan_blank_lines_and_bound() {
    let header = "#~a: 1\n#~b: [1, 2]\n";
    let gfa = format!("\x0b\x0c\n{header}S\t1\tACGT\n");
    let (bytes, nodes, _) = header_estimate(Kind::Gfa, gfa.as_bytes(), 1 << 20, 1000);
    assert_eq!(bytes, header.len());
    assert!(nodes > 0);
    let engine = Engine::new().unwrap();
    let (payload, _) = engine.strip_bytes(Container::Gfa, gfa.as_bytes()).unwrap();
    assert_eq!(payload, b"\x0b\x0c\nS\t1\tACGT\n");
    // A FASTA of stray lines with no `>`: a plain scan reads them all
    // (re-review of #308: comments and stray lines cost nothing), and
    // so does an inflating one within its bound.
    let junk = format!("{}{header}", "ACGT\n".repeat(100_000)).replace("#~", ";~");
    let found = header_estimate(Kind::Fasta, junk.as_bytes(), 1000, 77);
    assert_eq!(found.0, header.len());
    assert!(found.1 < 77 && found.2 == 0, "{found:?}");
    assert_eq!(
        inflated_header_estimate(Kind::Fasta, &gzip(junk.as_bytes()), 1000, 77).unwrap(),
        found
    );
    // Past its bound, an inflating scan stops and charges the limits.
    let mut scan = HeaderScan::new(Kind::Fasta, 1000, 77, Some(4096));
    assert!(!scan.feed(junk.as_bytes()));
    assert_eq!(scan.finish(), (1000, 77, 77_000));
    // Header lines do not count toward the bound.
    let headers = format!(";~a: 1\n{}>s\nACGT\n", ";~b: 2\n".repeat(1000));
    // (Only each line's prefix, 2 bytes, is counted before it is seen.)
    let mut scan = HeaderScan::new(Kind::Fasta, 1 << 20, 1 << 20, Some(4096));
    assert!(!scan.feed(headers.as_bytes()));
    assert_eq!(scan.finish().0, headers.find('>').unwrap());
    // GFF3 pragmas and GFA comments in a plain scan: what was found.
    let gff3 = format!(
        "##gff-version 3\n{header}{}chr1\t.\tgene\t1\t2\t.\t+\t.\tID=a\n",
        "##sequence-region chr1 1 1000\n".repeat(60_000)
    );
    let (bytes, nodes, expansion) = header_estimate(Kind::Gff3, gff3.as_bytes(), 1000, 77);
    assert_eq!((bytes, expansion), (header.len(), 0));
    assert!(nodes < 77);
}

/// Review of #308 (L-D): the header's size is counted without writing
/// it, so room for writing it can be reserved first.
#[test]
fn header_size_is_counted_without_writing() {
    let engine = Engine::new().unwrap();
    let base = record(&engine);
    for value in [
        Value::String("a\n@>".repeat(5000)),
        Value::Array(vec![Value::String("x".to_owned()); 300]),
    ] {
        let record = with(&base, "x", value);
        for kind in [Kind::Fasta, Kind::Gfa] {
            let whole = serialize::header(&record, kind).unwrap();
            let size =
                serialize::header_size_within(&record, kind, usize::MAX, usize::MAX).unwrap();
            assert!(
                size >= whole.len() && size <= whole.len() + 3,
                "{size} {}",
                whole.len()
            );
            // Bounded as the writer is.
            let part = serialize::header_within(&record, kind, 4000, 50).unwrap();
            let counted = serialize::header_size_within(&record, kind, 4000, 50).unwrap();
            assert!(
                counted + 200 >= part.len() && counted <= part.len() + 200,
                "{counted} {}",
                part.len()
            );
        }
    }
}

/// Review of #305 (round 3, M-2): a header past its limits is written
/// only so far, with memory bounded by the limits, and combine fails
/// with the very diagnostic the whole header gives: the same code,
/// message and line, in each container.
#[test]
fn a_header_past_its_limits_is_written_only_so_far() {
    let engine = Engine::new().unwrap();
    let base = record(&engine);
    let gff3_base = engine
        .read_metadata(
            Container::Gff3,
            &std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../examples/fhgff3/annotation.fhgff3.gff3"),
            )
            .unwrap(),
        )
        .unwrap();
    let max_bytes = engine.size_limit(LimitKind::HeaderBytes);
    let max_lines = engine.size_limit(LimitKind::HeaderLines);
    let cases = [
        // Line breaks: two lines per character pair (the line limit
        // first), and long lines (the byte limit first).
        ("newlines", Value::String("a\n".repeat(60_000))),
        (
            "long lines",
            Value::String(format!("{}\n", "a".repeat(500)).repeat(3000)),
        ),
        // Escaped in FASTA (`@` -> `\x40`), and wrapped.
        ("escapes", Value::String("@\n".repeat(200_000))),
        // Many short lines, under the byte limit.
        (
            "lines",
            Value::Array(vec![Value::String("x".to_owned()); 12_000]),
        ),
    ];
    let mut codes = std::collections::BTreeSet::new();
    for (name, value) in cases {
        let gff3_record = with(&gff3_base, "x", value.clone());
        let record = with(&base, "x", value);
        for (container, lead) in [
            (Container::Fasta, &b""[..]),
            (Container::Gfa, b""),
            (Container::Gff3, b"##gff-version 3\n"),
        ] {
            let kind = container.kind().unwrap();
            let record = if kind == Kind::Gff3 {
                &gff3_record
            } else {
                &record
            };
            let stamped = with_checksum(record, PLACEHOLDER);
            let whole = serialize::header(&stamped, kind).unwrap();
            let part = serialize::header_within(&stamped, kind, max_bytes, max_lines).unwrap();
            assert!(part.len() < whole.len(), "{name} {container:?}");
            assert!(
                part.len() < 2 * max_bytes,
                "{name} {container:?}: {}",
                part.len()
            );
            let cut = part.rfind(";~").or_else(|| part.rfind("#~")).unwrap();
            assert_eq!(&part[..cut], &whole[..cut], "{name} {container:?}");
            let data = match kind {
                Kind::Fasta => &b">s\nACGT\n"[..],
                Kind::Gfa => b"S\t1\tACGT\n",
                Kind::Gff3 => b"chr1\t.\tgene\t1\t4\t.\t+\t.\tID=g\n",
            };
            let mut file = lead.to_vec();
            file.extend_from_slice(whole.as_bytes());
            file.extend_from_slice(data);
            let report = engine
                .verify_bytes(Operation::Verify, container, &file)
                .unwrap();
            let expected = first_error(&report, &[Layer::Framing]).unwrap();
            let mut sequence = lead.to_vec();
            sequence.extend_from_slice(data);
            match engine.combine_value(record, &sequence, container) {
                Err(CombineError::Rejected(d)) => {
                    assert_eq!(*d, expected, "{name} {container:?}")
                }
                other => panic!("{name} {container:?}: {other:?}"),
            }
            codes.insert(expected.code);
        }
    }
    assert_eq!(
        codes.into_iter().collect::<Vec<_>>(),
        ["LIMIT.header-bytes", "LIMIT.header-lines"]
    );
}

/// A header within the limits is written whole.
#[test]
fn a_header_within_its_limits_is_written_whole() {
    let engine = Engine::new().unwrap();
    let record = with(&record(&engine), "x", Value::String("a>@\n".repeat(1000)));
    for kind in [Kind::Fasta, Kind::Gfa, Kind::Gff3] {
        let whole = serialize::header(&record, kind).unwrap();
        assert_eq!(
            serialize::header_within(&record, kind, whole.len(), whole.lines().count()).unwrap(),
            whole
        );
    }
}
