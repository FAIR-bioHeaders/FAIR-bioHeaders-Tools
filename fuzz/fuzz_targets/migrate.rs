#![no_main]
//! specs/020 P9 (contracts/migrate.md M14.2 Fuzz): `migrate` never panics
//! and never fails internally, is never `migrated` unless the output
//! verifies under its target and keeps the payload, and its stream form
//! gives what `migrate_bytes` gives however the input is split.
//!
//! Byte 0 bit 0 picks the mode. **Arbitrary** (0): byte 0 / 2 picks the
//! container (% 7); byte 1 splits the rest: the first `byte1 * len / 256`
//! bytes are a patch document (RFC 6902 JSON), the remainder the input.
//! **Built** (1): a valid source file is made from the bytes, so that
//! `migrated` is reached: byte 0 / 2 picks FHR 2.1 FASTA, FHR 2.1 GFA or
//! FHGFF3 1.2 GFF3 (% 3); byte 1 is the length of a `documentation` value
//! taken from the rest (markers, quotes, line breaks and `#` included), and
//! what follows becomes the payload (sequence letters, or GFF3 directives
//! and a feature). The file is stamped by `combine_value`; byte 2 bit 3
//! adds a YAML comment line to its header (restamped).
//!
//! In both modes byte 2 bit 0 asks for `check_only`, bit 1 gzips the input
//! (built mode), bit 2 migrates under an engine whose `header_bytes` is 2048
//! (the held-lines paths), and bits 4-7 with the input length seed the
//! stream's split points and output budget. In built GFF3 files, bit 0 of
//! the first byte after the header bytes adds a header line after the
//! directives (a late header line).
use fair_bioheaders_tools::migrate::{
    MigrateError, MigrateOptions, MigratePhase, MigrateStatus, Migration, parse_patch,
};
use fair_bioheaders_tools::{
    Container, Engine, EngineBuilder, EngineError, LimitKind, Operation, Value,
};
use libfuzzer_sys::fuzz_target;
use std::io::Write as _;
use std::sync::OnceLock;

static ENGINE: OnceLock<Engine> = OnceLock::new();
/// An engine with a small `header_bytes`, so that the held-lines paths
/// (the early decision, a late header line, the limit) are reached.
static SMALL: OnceLock<Engine> = OnceLock::new();

/// The small engine's `header_bytes`.
const SMALL_HEADER_BYTES: u64 = 2048;

const CONTAINERS: [Container; 7] = [
    Container::Auto,
    Container::Fasta,
    Container::FhpFasta,
    Container::Gfa,
    Container::Gff3,
    Container::MetadataYaml,
    Container::MetadataJson,
];

const FHR21: &str = r#"{"schema": "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json",
 "schemaVersion": "2.1", "genome": "Synthetic genome",
 "taxon": {"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"},
 "version": "1.0.0", "metadataAuthor": [{"name": "A. Person"}],
 "assemblyAuthor": [{"name": "A. Person"}], "dateCreated": "2026-12-20",
 "masking": "not-masked", "checksum": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}"#;

const FHGFF3_12: &str = r#"{"schema": "https://w3id.org/fair-bioheaders/fhgff3/v0.8.0", "schemaVersion": "1.2",
 "annotation": "Synthetic annotation",
 "taxon": {"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"},
 "version": "1.0.0", "metadataAuthor": [{"name": "A. Person"}], "dateCreated": "2026-12-20",
 "derivedFrom": [{"headerType": "FHR", "checksum": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", "relationship": "annotates"}],
 "checksum": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}"#;

/// Any internal error is a bug: the engine's guard turns a panic into one,
/// and every migrate bug is one (`migrate bug [tag]`).
fn no_internal(e: &MigrateError) {
    if let Some(EngineError::Internal { .. }) = e.engine_error() {
        panic!("internal error: {e}");
    }
}

/// A small deterministic generator for split points.
struct Splits(u64);

impl Splits {
    fn next(&mut self, max: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        1 + (self.0 % max as u64) as usize
    }
}

/// A valid source file of `kind` from `rest`, or `None` when the engine
/// does not stamp it.
fn built(
    engine: &Engine,
    kind: u8,
    doc_len: u8,
    rest: &[u8],
    comment: bool,
    late: bool,
) -> Option<(Container, Vec<u8>)> {
    let (container, template) = match kind % 3 {
        0 => (Container::Fasta, FHR21),
        1 => (Container::Gfa, FHR21),
        _ => (Container::Gff3, FHGFF3_12),
    };
    let at = (doc_len as usize).min(rest.len());
    let (doc, payload) = rest.split_at(at);
    let mut record = engine
        .read_metadata(Container::MetadataJson, template.as_bytes())
        .ok()?;
    if !doc.is_empty() {
        let Value::Object(members) = &mut record else {
            return None;
        };
        let doc = String::from_utf8_lossy(doc).into_owned();
        members.insert(
            members.len() - 1,
            ("documentation".into(), Value::String(doc)),
        );
    }
    let letters: Vec<u8> = payload
        .iter()
        .map(|b| b"ACGTN\n"[*b as usize % 6])
        .collect();
    let body: Vec<u8> = match container {
        Container::Fasta => [b">c1\n".as_slice(), &letters, b"\n"].concat(),
        Container::Gfa => [
            b"H\tVN:Z:1.0\nS\ts1\t".as_slice(),
            &letters
                .iter()
                .copied()
                .filter(|b| *b != b'\n')
                .collect::<Vec<_>>(),
            b"\n",
        ]
        .concat(),
        _ => {
            let mut body = b"##gff-version 3\n".to_vec();
            for i in 0..payload.len() {
                body.extend_from_slice(format!("##sequence-region ctg{i} 1 100\n").as_bytes());
            }
            body.extend_from_slice(b"ctg1\t.\tgene\t1\t4\t.\t+\t.\tID=g1\n");
            body
        }
    };
    let mut file = engine.combine_value(&record, &body, container).ok()?.output;
    let prefix: &[u8] = if container == Container::Fasta {
        b";~"
    } else {
        b"#~"
    };
    let mut changed = false;
    if late && container == Container::Gff3 {
        // A header comment line after the directives, just before the
        // feature: a header line late in the block (the held-lines rule).
        let at = file.windows(5).position(|w| w == b"ctg1\t")?;
        let mut line = prefix.to_vec();
        line.extend_from_slice(b"# a late header line\n");
        file.splice(at..at, line);
        changed = true;
    }
    if comment {
        // A comment line after the first header line.
        let start = file.windows(2).position(|w| w == prefix)?;
        let end = start + file[start..].iter().position(|b| *b == b'\n')? + 1;
        let mut line = prefix.to_vec();
        line.extend_from_slice(b"# a fuzz comment\n");
        file.splice(end..end, line);
        changed = true;
    }
    if changed {
        // Restamped.
        let report = engine
            .verify_bytes(Operation::Verify, container, &file)
            .ok()?;
        let c = report.checksum?;
        let (stated, computed) = (c.stated?, c.computed?);
        let text = String::from_utf8(file).ok()?;
        file = text.replacen(&stated, &computed, 1).into_bytes();
    }
    Some((container, file))
}

/// `migrate_stream` over `input` with split points from `splits`.
fn streamed(
    engine: &Engine,
    container: Container,
    input: &[u8],
    options: &MigrateOptions,
    splits: &mut Splits,
) -> Result<Migration, MigrateError> {
    let budget = [1, 7, 4096, 1 << 20][splits.next(4) - 1];
    let mut stream = engine
        .migrate_stream(container, options.clone())?
        .with_output_budget(budget);
    let mut rest = input;
    while !rest.is_empty() {
        let n = splits.next(4096).min(rest.len());
        stream.hash(&rest[..n])?;
        rest = &rest[n..];
    }
    match stream.end_hash()? {
        MigratePhase::Done(m) => Ok(*m),
        _ => {
            let mut out = Vec::new();
            let mut rest = input;
            while !rest.is_empty() {
                let n = splits.next(4096).min(rest.len());
                let consumed = stream.write(&rest[..n], &mut out)?;
                assert!(consumed > 0 || n == 0);
                rest = &rest[consumed..];
            }
            let mut m = stream.finish(&mut out)?;
            if m.status == MigrateStatus::Migrated {
                m.output = Some(out);
            }
            Ok(m)
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let builder = ENGINE.get_or_init(|| Engine::new().unwrap());
    if data.len() < 3 {
        return;
    }
    // Byte 2 bit 2: migrate under the small engine.
    let engine = if data[2] & 4 != 0 {
        SMALL.get_or_init(|| {
            EngineBuilder::new()
                .limit(LimitKind::HeaderBytes, SMALL_HEADER_BYTES)
                .build()
                .unwrap()
        })
    } else {
        builder
    };
    let rest = &data[3..];
    let mut options = MigrateOptions::default();
    options.check_only = data[2] & 1 == 1;
    let (container, input) = if data[0] & 1 == 0 {
        let container = CONTAINERS[(data[0] >> 1) as usize % CONTAINERS.len()];
        let at = data[1] as usize * rest.len() / 256;
        let (patch, input) = rest.split_at(at);
        if !patch.is_empty() {
            if let Ok(operations) = parse_patch(engine, patch) {
                options.operations = operations;
            }
        }
        (container, input.to_vec())
    } else {
        // Files are built under the default engine (their headers may be
        // over the small engine's limit: migrate must then refuse them).
        let late = rest.first().is_some_and(|b| b & 1 == 1);
        let Some((container, file)) =
            built(builder, data[0] >> 1, data[1], rest, data[2] & 8 != 0, late)
        else {
            return;
        };
        let file = if data[2] & 2 != 0 {
            flate2_free_gzip(&file)
        } else {
            file
        };
        (container, file)
    };
    let result = engine.migrate_bytes(container, &input, &options);
    let mut splits = Splits(u64::from(data[2] >> 4) << 32 | input.len() as u64 | 1);
    let stream = streamed(engine, container, &input, &options, &mut splits);
    let migration = match (result, stream) {
        (Err(e), Err(s)) => {
            no_internal(&e);
            no_internal(&s);
            assert_eq!(e.usage_code(), s.usage_code(), "{e} / {s}");
            return;
        }
        (Ok(m), Ok(s)) => {
            assert_eq!(m.to_json(engine), s.to_json(engine), "stream document");
            assert_eq!(m.output, s.output, "stream output");
            m
        }
        (Err(e), Ok(_)) => {
            no_internal(&e);
            panic!("only migrate_bytes failed: {e}");
        }
        (Ok(_), Err(s)) => {
            no_internal(&s);
            panic!("only the stream failed: {s}");
        }
    };
    if migration.status != MigrateStatus::Migrated {
        assert!(migration.output.is_none());
        return;
    }
    let Some(output) = migration.output.as_deref() else {
        assert!(options.check_only);
        return;
    };
    // `Migration::container` is crate-private (T054a item 9): under
    // `Auto` the output's own sniff names the container read.
    let read = if container == Container::Auto {
        engine
            .verify_bytes(Operation::Verify, Container::Auto, output)
            .unwrap()
            .container
    } else {
        container
    };
    let report = engine
        .verify_bytes(Operation::Verify, read, output)
        .unwrap();
    assert!(report.is_valid(), "{:?}", report.first_error());
    if read != Container::MetadataYaml && read != Container::MetadataJson {
        let before = engine.strip_bytes(read, &input).unwrap().0;
        let after = engine.strip_bytes(read, output).unwrap().0;
        assert_eq!(before, after, "payload changed");
        assert_eq!(
            report.checksum.and_then(|c| c.computed),
            migration.checksum_after
        );
    }
});

/// A stored (uncompressed) gzip member: the transport path without a
/// deflate dependency here.
fn flate2_free_gzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    for (i, block) in bytes.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= bytes.len();
        out.push(u8::from(last));
        let len = block.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    if bytes.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    let mut crc = crc32fast::Hasher::new();
    crc.update(bytes);
    out.write_all(&crc.finalize().to_le_bytes()).unwrap();
    out.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
    out
}
