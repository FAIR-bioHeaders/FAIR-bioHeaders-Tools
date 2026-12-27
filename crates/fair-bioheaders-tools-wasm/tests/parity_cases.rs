// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Wasm == native parity cases (specs/017-wasm-core, FR-008).
//!
//! Every input of the existing manifests that the first Wasm exports can
//! take runs here through the native build of `fhcore_wasm::api`, the code
//! the module runs. Each call and its exact native result (`rc`, the JSON
//! text, the SHA-256 of any binary output) is one JSON line. With
//! `FH_WASM_CASES=<path>` the lines are written there, and the Node and
//! Chicory harnesses (`js/test/parity.test.js`, `java/.../ParityTest.java`)
//! replay every line through the Wasm module and require identical bytes.
//!
//! Inputs:
//! - C-FROZEN, C-SOURCE, C-FHT and C-POLICY files: verify and validate, with
//!   the manifest's container and with `auto`, whole and streamed in
//!   61-byte chunks (and one byte at a time for the first files); the
//!   C-SOURCE files also under a narrow-limits engine;
//! - every `gff3-header-report-parity.json` entry: the header report, with
//!   its genome;
//! - every `strip-parity.json` entry: strip;
//! - every input of `seqcol-parity.json` and `vitalstats-parity.json`
//!   (files, inline and repeat recipes): verify, SeqCol (whole and chunked)
//!   and vitalStats (whole and chunked, interface 0.8: at 61 bytes, 64 KiB
//!   and byte by byte for small inputs, at seeded random splits with empty
//!   chunks, under narrow header and in-memory limits, across the 1 MiB
//!   windows, at gzip member and BGZF block boundaries, between CR and LF,
//!   and fed on after the verdict);
//! - every `combine-parity.json` entry (combine; the plain sequences also
//!   gzip- and BGZF-compressed; the successes also under narrow limits;
//!   chunked, interface 0.9: each pass in 61-byte or 64 KiB pieces, a
//!   quarter also as gzip at seeded cuts and as BGZF cut at its block
//!   boundaries, an eighth under narrow limits; and the chunked combine's
//!   own cases: GFF3 version lines split at their CR and LF, a high-ratio
//!   gzip, gzip faults, metadata refused at the start, second passes that
//!   differ from the first) and
//!   every `convert-parity.json` entry (convert; the successes also under
//!   narrow limits, the metadata files also under a small `metadata_bytes`;
//!   chunked, interface 0.10: in 61-byte or 64 KiB pieces, a quarter also as
//!   gzip at seeded cuts and as BGZF cut at its block boundaries, an eighth
//!   under narrow limits; and the chunked convert's own cases: argument
//!   failures, empty inputs and chunks, a late header line, gzip faults and
//!   members, a high-ratio gzip, metadata over its limit, header lines over
//!   the in-memory limit);
//! - parent links (rule C3): every configuration of
//!   `c3-parentlink-golden.json` (each checked natively against the golden
//!   summary, which the C ABI and PyO3 suites pin), its parents and target
//!   again as gzip and BGZF, every pooled read of
//!   `genome-reference-parity.json` as a parent (alone, with `auto`, and all
//!   at once), the C ABI suite's reference views, labels, limits and
//!   argument failures;
//! - FHGM model checks (`fh_fhgm_check_models`): every entry of
//!   `fhgm-parity.json` whose contract selection the call can express (each
//!   checked natively against `Engine::fhgm_check_models` and counted
//!   against the reference's recorded result), a closed lane, a quarter
//!   under narrow limits, synthetic carriers (many records, many feature
//!   rows, revision chains, many and repeated predecessors), byte-level
//!   variants (empty, gzip, CR line ends, truncated) and argument failures;
//! - migrate (interface 0.12, specs/020 contracts/migrate.md M13.2,
//!   M14.4): every C-FROZEN and C-SOURCE vector migrated whole with its
//!   manifest's container (one in four also chunked, one in eight as a
//!   check); the M14.4 parity set (a migrated FASTA with markers,
//!   needs-input, a refused checksum, unchanged, a GFF3 with a ledger, a
//!   usage error); the options and every kind of usage error, unknown
//!   containers, gzip, BGZF, metadata YAML and JSON, a large body; the
//!   chunked migrate split byte by byte, at seeded cuts and in pieces
//!   larger than a write releases, with no pass 2 (`done`), and with second
//!   passes that differ from the first (`MIGRATE.input-changed`), each
//!   checked natively against the whole-input migrate; and the ledger
//!   merge (new, again, a conflict, an identity entry, none, ledgers that
//!   do not read or cannot be written back, entries that are not ledger
//!   entries), and the migrate cases of the cross-binding table;
//! - engine options (that table's too), invalid arguments and genome names.
//!
//! The divergence markers (`reference_raises`, `inexact`, `raised.exact`)
//! are fields of the JSON, so they are compared like every other field; the
//! receipt counts them.

#[path = "../../fair-bioheaders-tools/tests/binding_table/mod.rs"]
mod binding_table;
#[path = "../../fair-bioheaders-tools/tests/corpus/mod.rs"]
mod corpus;

use corpus::{C_FROZEN, C_POLICY, C_SOURCE, Pin};
use data_encoding::BASE64;
use fair_bioheaders_tools::Engine;
use fhcore_wasm::api::{self, Failure, Genome};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

const C_FHT: Pin = Pin {
    label: "C-FHT",
    env: "FH_SPEC_34BBE21A",
    commit: "34bbe21ac68a99c6e9324cbe7b6a66cd449fbe3b",
    manifest: "conformance/fht-v0.7.0/manifest.json",
    sha256: "238682707a799c274b24388159d392e74c42d16ef96593b49bb483db3f642e3a",
    count: 93,
};

/// Engines the cases use, by the options JSON the host passes.
const DEFAULT: &str = "";
const NARROW: &str = r#"{"limits":{"header_bytes":512,"yaml_nodes":40,"scalar_bytes":64}}"#;
const FHT_LANE: &str = r#"{"draft_lanes":["fht"]}"#;
const TEST_NARROW: &str = r#"{"profile":"test-narrow"}"#;
/// A 64 KiB `in_memory_decompressed_bytes`: the framer's retained-header
/// limit (since interface 0.5 not the SeqCol collection's).
const SMALL_MEMORY: &str = r#"{"limits":{"in_memory_decompressed_bytes":65536}}"#;
/// A 64 KiB `seqcol_memory_bytes`: the SeqCol collection limit (interface 0.5).
const SMALL_SEQCOL: &str = r#"{"limits":{"seqcol_memory_bytes":65536}}"#;
/// A 512-byte `metadata_bytes`: metadata files over it are a limit rejection.
const SMALL_METADATA: &str = r#"{"limits":{"metadata_bytes":512}}"#;
/// Narrow parent-link limits: two parents, 8-byte labels.
const PL_NARROW: &str = r#"{"limits":{"parent_link_parents":2,"parent_link_label_bytes":8}}"#;
/// A raised parent-link limit: 5,000 parents.
const PL_RAISED: &str = r#"{"raise_limits":{"parent_link_parents":5000}}"#;
/// Tools#319, the limit order: `header_bytes` crossed first (header byte
/// 301; the in-memory limit at 901).
const ORDER_HEADER: &str = r#"{"limits":{"header_bytes":300,"in_memory_decompressed_bytes":2700}}"#;
/// The in-memory limit crossed first (header byte 301; `header_bytes` at 901).
const ORDER_MEMORY: &str = r#"{"limits":{"header_bytes":900,"in_memory_decompressed_bytes":900}}"#;
/// Both crossed at header byte 301 (`LIMIT.header-bytes`).
const ORDER_TIE: &str = r#"{"limits":{"header_bytes":300,"in_memory_decompressed_bytes":900}}"#;
/// The in-memory limit crossed at header byte 21,846, `header_bytes` at
/// 100,001: a 150 KB header line read whole crosses both in one piece.
const ORDER_LARGE: &str =
    r#"{"limits":{"header_bytes":100000,"in_memory_decompressed_bytes":65536}}"#;
/// A metadata file: the in-memory limit crossed first (byte 401; 601 for
/// `metadata_bytes`).
const ORDER_META_MEMORY: &str =
    r#"{"limits":{"metadata_bytes":600,"in_memory_decompressed_bytes":400}}"#;
/// A metadata file: both crossed at byte 401 (`LIMIT.metadata-bytes`).
const ORDER_META_TIE: &str =
    r#"{"limits":{"metadata_bytes":400,"in_memory_decompressed_bytes":400}}"#;

/// Where an input comes from: a file the harness reads, or inline bytes.
#[derive(Clone)]
enum Input {
    Path(PathBuf),
    Bytes(Vec<u8>),
}

impl Input {
    fn bytes(&self) -> Vec<u8> {
        match self {
            Input::Path(p) => std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())),
            Input::Bytes(b) => b.clone(),
        }
    }

    fn json(&self) -> Json {
        match self {
            Input::Path(p) => json!({"path": p}),
            Input::Bytes(b) => json!({"b64": BASE64.encode(b)}),
        }
    }
}

struct Cases {
    out: Option<std::io::BufWriter<std::fs::File>>,
    engines: BTreeMap<&'static str, Engine>,
    count: BTreeMap<&'static str, usize>,
    markers: BTreeMap<&'static str, usize>,
    ids: BTreeSet<String>,
    /// The result document of each `limit-order/` case, by id.
    last_json: BTreeMap<String, String>,
}

fn outcome(result: Result<String, Failure>) -> (i32, String) {
    match result {
        Ok(json) => (api::rc::OK, json),
        Err(f) => (f.code, f.to_json()),
    }
}

impl Cases {
    fn new() -> Cases {
        let out = std::env::var_os("FH_WASM_CASES").map(|p| {
            let path = PathBuf::from(p);
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).unwrap();
            }
            std::io::BufWriter::new(std::fs::File::create(&path).expect("FH_WASM_CASES"))
        });
        let mut engines = BTreeMap::new();
        for options in [
            DEFAULT,
            NARROW,
            FHT_LANE,
            TEST_NARROW,
            SMALL_MEMORY,
            SMALL_SEQCOL,
            SMALL_METADATA,
            PL_NARROW,
            PL_RAISED,
            ORDER_HEADER,
            ORDER_MEMORY,
            ORDER_TIE,
            ORDER_LARGE,
            ORDER_META_MEMORY,
            ORDER_META_TIE,
        ] {
            engines.insert(options, api::engine_new(options.as_bytes()).expect(options));
        }
        Cases {
            out,
            engines,
            count: BTreeMap::new(),
            markers: BTreeMap::new(),
            ids: BTreeSet::new(),
            last_json: BTreeMap::new(),
        }
    }

    /// `options` as an engine the cases may use. The texts of a data file
    /// are kept for the whole run, like the constants above.
    fn add_engine(&mut self, options: String) -> &'static str {
        let options: &'static str = options.leak();
        self.engines
            .entry(options)
            .or_insert_with(|| api::engine_new(options.as_bytes()).expect(options));
        options
    }

    fn engine(&self, options: &str) -> &Engine {
        &self.engines[options]
    }

    fn emit(
        &mut self,
        call: &'static str,
        mut case: Json,
        rc: i32,
        json: String,
        data: Option<&[u8]>,
    ) {
        let id = case["id"].as_str().unwrap().to_owned();
        assert!(self.ids.insert(id.clone()), "duplicate case id {id}");
        // Every result is a JSON document, success or failure.
        let parsed: Json = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{id}: {e}"));
        for (marker, present) in [
            ("reference_raises", !parsed["reference_raises"].is_null()),
            (
                "inexact",
                parsed["inexact"].as_array().is_some_and(|a| !a.is_empty()),
            ),
            ("raised_inexact", parsed["raised"]["exact"] == json!(false)),
        ] {
            if present {
                *self.markers.entry(marker).or_default() += 1;
            }
        }
        *self.count.entry(call).or_default() += 1;
        if id.starts_with("limit-order/") {
            self.last_json.insert(id.clone(), json.clone());
        }
        case["call"] = json!(call);
        case["rc"] = json!(rc);
        case["json"] = json!(json);
        case["data_sha256"] = json!(data.map(corpus::sha256_hex));
        if let Some(out) = &mut self.out {
            serde_json::to_writer(&mut *out, &case).unwrap();
            out.write_all(b"\n").unwrap();
        }
    }

    fn verify(&mut self, id: &str, options: &'static str, op: i32, c: i32, input: &Input) {
        let bytes = input.bytes();
        let (rc, json) = outcome(api::verify_bytes(self.engine(options), op, c, &bytes));
        let case =
            json!({"id": id, "engine": options, "op": op, "container": c, "data": input.json()});
        self.emit("verify", case, rc, json, None);
    }

    /// The host's chunked read: feed `chunk`-byte pieces, stopping early
    /// for validate once complete (as `verify_reader`), then finish. A
    /// failed feed or finish is the case's result.
    fn stream(
        &mut self,
        id: &str,
        options: &'static str,
        op: i32,
        c: i32,
        chunk: usize,
        input: &Input,
    ) {
        let bytes = input.bytes();
        let result = (|| {
            let mut stream = api::stream_new(self.engine(options), op, c)?;
            for piece in bytes.chunks(chunk) {
                let progress = api::stream_feed(&mut stream, piece)?;
                if op == 0 && progress.contains("\"complete\"") {
                    break;
                }
            }
            api::stream_finish(stream)
        })();
        let (rc, json) = outcome(result);
        // A chunked read gives the whole-input result.
        let whole = outcome(api::verify_bytes(self.engine(options), op, c, &bytes));
        assert_eq!((rc, &json), (whole.0, &whole.1), "{id}: stream != bytes");
        let case = json!({"id": id, "engine": options, "op": op, "container": c, "chunk": chunk, "data": input.json()});
        self.emit("stream", case, rc, json, None);
    }

    fn header_report(
        &mut self,
        id: &str,
        label: &str,
        target: &Input,
        genome: Option<(&str, i32, &Input)>,
    ) {
        let bytes = target.bytes();
        let genome_bytes = genome.map(|(_, _, g)| g.bytes());
        let g = genome.map(|(l, c, _)| Genome {
            label: l,
            container: c,
            bytes: genome_bytes.as_deref().unwrap(),
        });
        let (rc, json) = outcome(api::header_report(self.engine(DEFAULT), label, &bytes, g));
        let mut case = json!({"id": id, "engine": DEFAULT, "label": label, "data": target.json(), "genome_c": api::C_NO_GENOME});
        if let Some((l, c, g)) = genome {
            case["genome_c"] = json!(c);
            case["genome_label"] = json!(l);
            case["genome"] = g.json();
        }
        self.emit("header_report", case, rc, json, None);
    }

    fn strip(&mut self, id: &str, c: i32, input: &Input) {
        self.strip_with(id, DEFAULT, c, input);
    }

    fn strip_with(&mut self, id: &str, options: &'static str, c: i32, input: &Input) {
        let bytes = input.bytes();
        let (rc, json, data) = match api::strip_bytes(self.engine(options), c, &bytes) {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        let case = json!({"id": id, "engine": options, "container": c, "data": input.json()});
        self.emit("strip", case, rc, json, data.as_deref());
    }

    /// The host's chunked strip: feed `chunk`-byte pieces (each piece's
    /// unconsumed rest again, until it is consumed) until the end or a
    /// rejection, then finish. The case's data is every payload byte the
    /// stream released, concatenated. Checked natively against the
    /// engine's pull-mode `strip_reader` fed the same input steps (an
    /// independent path), and against `strip_bytes` when the strip
    /// succeeds; no feed may release 2.1 MiB or more.
    fn strip_stream(&mut self, id: &str, c: i32, chunk: usize, input: &Input) {
        self.strip_stream_with(id, DEFAULT, c, chunk, input);
    }

    fn strip_stream_with(
        &mut self,
        id: &str,
        options: &'static str,
        c: i32,
        chunk: usize,
        input: &Input,
    ) {
        let bytes = input.bytes();
        let mut payload = Vec::new();
        let result = (|| {
            let mut stream = api::strip_stream_new(self.engine(options), c)?;
            'chunks: for piece in bytes.chunks(chunk) {
                let mut rest = piece;
                while !rest.is_empty() {
                    let (progress, data) = api::strip_stream_feed(&mut stream, rest)?;
                    assert!(data.len() < BOUND, "{id}: one feed released {}", data.len());
                    payload.extend(data);
                    let progress: Json = serde_json::from_str(&progress).unwrap();
                    if progress["progress"] == "rejected" {
                        break 'chunks;
                    }
                    let consumed = progress["consumed"].as_u64().unwrap() as usize;
                    assert!(consumed > 0, "{id}: no progress");
                    rest = &rest[consumed..];
                }
            }
            let (json, data) = api::strip_stream_finish(stream)?;
            payload.extend(data);
            Ok(json)
        })();
        let (rc, json) = outcome(result);
        if let Ok(container) = api::container(c) {
            let mut sink = Vec::new();
            let pulled = self.engine(options).strip_reader(
                container,
                Steps {
                    data: &bytes,
                    size: chunk,
                    step: if bytes.starts_with(&[0x1f, 0x8b]) {
                        1 << 10
                    } else {
                        1 << 16
                    },
                    left_in_chunk: 0,
                },
                &mut sink,
            );
            match &pulled {
                Ok(summary) => {
                    assert_eq!(sink, payload, "{id}: payload != strip_reader");
                    assert_eq!(
                        json,
                        strip_bytes_json(self.engine(options), c, &bytes, &payload, summary),
                        "{id}"
                    );
                }
                Err(fair_bioheaders_tools::StripError::Framing { written_bytes, .. }) => {
                    assert_eq!(sink, payload, "{id}: released payload != strip_reader");
                    let doc: Json = serde_json::from_str(&json).unwrap();
                    assert_eq!(doc["status"], "rejected", "{id}");
                    assert_eq!(doc["written_bytes"], json!(written_bytes), "{id}");
                    assert_eq!(*written_bytes, payload.len() as u64, "{id}");
                }
                Err(fair_bioheaders_tools::StripError::Engine(_)) => assert_ne!(rc, 0, "{id}"),
            }
        }
        let case = json!({"id": id, "engine": options, "container": c, "chunk": chunk, "data": input.json()});
        self.emit("strip_stream", case, rc, json, Some(&payload));
    }

    fn seqcol(&mut self, id: &str, input: &Input) {
        self.seqcol_with(id, DEFAULT, input);
    }

    fn seqcol_with(&mut self, id: &str, options: &'static str, input: &Input) {
        let bytes = input.bytes();
        let (rc, json) = outcome(api::seqcol_bytes(self.engine(options), &bytes));
        let case = json!({"id": id, "engine": options, "data": input.json()});
        self.emit("seqcol", case, rc, json, None);
    }

    /// The host's chunked SeqCol: feed `chunk`-byte pieces until the end or
    /// a rejection, then finish. Natively it must equal the whole-input
    /// SeqCol (`seqcol_bytes`, the engine's pull-mode `seqcol_reader`).
    fn seqcol_stream(&mut self, id: &str, chunk: usize, input: &Input) {
        self.seqcol_pieces(id, DEFAULT, Pieces::Uniform(chunk), false, input);
    }

    /// The chunked SeqCol in general: pieces of one size (case field
    /// `chunk`) or of the listed sizes (`chunks`, the rest of the input as
    /// a last piece); with `after_rejected` the host keeps feeding the
    /// pieces after a rejection (each feed must answer `rejected` again)
    /// before it finishes.
    fn seqcol_pieces(
        &mut self,
        id: &str,
        options: &'static str,
        pieces: Pieces,
        after_rejected: bool,
        input: &Input,
    ) {
        let bytes = input.bytes();
        let sizes = pieces.sizes(bytes.len());
        let result = (|| {
            let mut stream = api::seqcol_stream_new(self.engine(options))?;
            let mut rejected = false;
            let mut at = 0;
            for size in &sizes {
                let progress = api::seqcol_stream_feed(&mut stream, &bytes[at..at + size])?;
                at += size;
                if rejected {
                    assert!(
                        progress.contains("\"rejected\""),
                        "{id}: a feed after the rejection"
                    );
                }
                if progress.contains("\"rejected\"") {
                    rejected = true;
                    if !after_rejected {
                        break;
                    }
                }
            }
            api::seqcol_stream_finish(stream)
        })();
        let (rc, json) = outcome(result);
        let whole = outcome(api::seqcol_bytes(self.engine(options), &bytes));
        assert_eq!((rc, &json), (whole.0, &whole.1), "{id}: stream != bytes");
        let mut case = json!({"id": id, "engine": options, "data": input.json()});
        match pieces {
            Pieces::Uniform(chunk) => case["chunk"] = json!(chunk),
            Pieces::Listed(_) => case["chunks"] = json!(sizes),
        }
        if after_rejected {
            case["after_rejected"] = json!(true);
        }
        self.emit("seqcol_stream", case, rc, json, None);
    }

    fn vital_stats(&mut self, id: &str, input: &Input) {
        self.vital_stats_with(id, DEFAULT, input);
    }

    fn vital_stats_with(&mut self, id: &str, options: &'static str, input: &Input) {
        let bytes = input.bytes();
        let (rc, json) = outcome(api::vital_stats_bytes(self.engine(options), &bytes));
        let case = json!({"id": id, "engine": options, "data": input.json()});
        self.emit("vital_stats", case, rc, json, None);
    }

    /// The host's chunked vitalStats (interface 0.8): feed the pieces (of
    /// one size, or exactly the listed sizes, empty ones included) until the
    /// end or a `complete` answer, then finish; with `after_complete` the
    /// host feeds every piece, each later feed answering `complete` again.
    /// Natively it must equal the whole-input vitalStats.
    fn vital_stats_stream(
        &mut self,
        id: &str,
        options: &'static str,
        pieces: VsPieces,
        after_complete: bool,
        input: &Input,
    ) {
        let bytes = input.bytes();
        let sizes = match &pieces {
            VsPieces::Uniform(chunk) => Pieces::Uniform(*chunk).sizes(bytes.len()),
            VsPieces::Exact(sizes) => {
                assert_eq!(sizes.iter().sum::<usize>(), bytes.len(), "{id}: sizes");
                sizes.clone()
            }
        };
        let result = (|| {
            let mut stream = api::vital_stats_stream_new(self.engine(options))?;
            let mut complete = false;
            let mut at = 0;
            for size in &sizes {
                let progress = api::vital_stats_stream_feed(&mut stream, &bytes[at..at + size])?;
                at += size;
                if complete {
                    assert!(
                        progress.contains("\"complete\""),
                        "{id}: a feed after the verdict"
                    );
                }
                if progress.contains("\"complete\"") {
                    complete = true;
                    if !after_complete {
                        break;
                    }
                }
            }
            api::vital_stats_stream_finish(stream)
        })();
        let (rc, json) = outcome(result);
        let whole = outcome(api::vital_stats_bytes(self.engine(options), &bytes));
        assert_eq!((rc, &json), (whole.0, &whole.1), "{id}: stream != bytes");
        let mut case = json!({"id": id, "engine": options, "data": input.json()});
        match pieces {
            VsPieces::Uniform(chunk) => case["chunk"] = json!(chunk),
            VsPieces::Exact(_) => case["chunks"] = json!(sizes),
        }
        if after_complete {
            case["after_complete"] = json!(true);
        }
        self.emit("vital_stats_stream", case, rc, json, None);
    }

    /// Combine, as the host calls it; returns the native result (rc, JSON,
    /// output) for the caller's checks.
    #[allow(clippy::too_many_arguments)]
    fn combine(
        &mut self,
        id: &str,
        options: &'static str,
        meta_c: i32,
        metadata: &Input,
        seq_c: i32,
        sequence: &Input,
    ) -> (i32, Json, Vec<u8>) {
        let (rc, json, data) = match api::combine_bytes(
            self.engine(options),
            meta_c,
            &metadata.bytes(),
            seq_c,
            &sequence.bytes(),
        ) {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        let case = json!({"id": id, "engine": options, "meta_c": meta_c, "metadata": metadata.json(), "seq_c": seq_c, "sequence": sequence.json()});
        let parsed = serde_json::from_str(&json).unwrap();
        self.emit("combine", case, rc, json, data.as_deref());
        (rc, parsed, data.unwrap_or_default())
    }

    /// The host's chunked combine (interface 0.9): new, pass 1 (the
    /// sequence in `hash` pieces, until the end or `rejected`), its end,
    /// pass 2 (`second`, or the sequence again, in `write` pieces, each fed
    /// again from what it consumed, until the end or `rejected`), finish.
    /// The data is every output byte released, concatenated. Without
    /// `second` it must equal the whole-input combine natively.
    #[allow(clippy::too_many_arguments)]
    fn combine_stream(
        &mut self,
        id: &str,
        options: &'static str,
        meta_c: i32,
        metadata: &Input,
        seq_c: i32,
        sequence: &Input,
        hash: VsPieces,
        write: VsPieces,
        second: Option<&Input>,
    ) -> (i32, String, Option<Vec<u8>>) {
        let bytes = sequence.bytes();
        let again = second.map_or_else(|| bytes.clone(), Input::bytes);
        let sizes = |pieces: &VsPieces, len: usize| match pieces {
            VsPieces::Uniform(chunk) => Pieces::Uniform(*chunk).sizes(len),
            VsPieces::Exact(sizes) => {
                assert_eq!(sizes.iter().sum::<usize>(), len, "{id}: sizes");
                sizes.clone()
            }
        };
        let (hash_sizes, write_sizes) = (sizes(&hash, bytes.len()), sizes(&write, again.len()));
        let engine = self.engine(options);
        let result: Result<(String, Vec<u8>), Failure> = (|| {
            let (mut stream, progress) =
                api::combine_stream_new(engine, meta_c, &metadata.bytes(), seq_c)?;
            let mut rejected = progress == "rejected";
            let mut at = 0;
            for size in &hash_sizes {
                if rejected {
                    break;
                }
                let progress = api::combine_stream_hash(&mut stream, &bytes[at..at + size])?;
                at += size;
                rejected = progress.contains("\"rejected\"");
            }
            stream.expect(api::CombineCall::HashEnd)?;
            let progress = api::combine_stream_hash_end(&mut stream)?;
            let mut output = Vec::new();
            if progress.contains("\"write\"") {
                let mut at = 0;
                'pieces: for size in &write_sizes {
                    let mut rest = &again[at..at + size];
                    at += size;
                    loop {
                        stream.expect(api::CombineCall::Write)?;
                        let (json, data) = api::combine_stream_write(&mut stream, rest)?;
                        assert!(
                            data.len() < (2 << 20) + 1032 * 1024 + 64 * 1024,
                            "{id}: a write released {} bytes",
                            data.len()
                        );
                        output.extend_from_slice(&data);
                        let progress: Json = serde_json::from_str(&json).unwrap();
                        if progress["progress"] == "rejected" {
                            break 'pieces;
                        }
                        let consumed = progress["consumed"].as_u64().unwrap() as usize;
                        assert!(rest.is_empty() || consumed > 0, "{id}: no progress");
                        rest = &rest[consumed..];
                        if rest.is_empty() {
                            break;
                        }
                    }
                }
            }
            let (json, data) = api::combine_stream_finish(stream)?;
            output.extend_from_slice(&data);
            Ok((json, output))
        })();
        let (rc, json, data) = match result {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        if second.is_none() {
            let whole = match api::combine_bytes(engine, meta_c, &metadata.bytes(), seq_c, &bytes) {
                Ok((json, data)) => (api::rc::OK, json, Some(data)),
                Err(f) => (f.code, f.to_json(), None),
            };
            assert_eq!(
                (rc, &json, &data),
                (whole.0, &whole.1, &whole.2),
                "{id}: the chunked combine differs from the whole-input one"
            );
        }
        let mut case = json!({"id": id, "engine": options, "meta_c": meta_c, "metadata": metadata.json(), "seq_c": seq_c, "sequence": sequence.json()});
        for (key, pieces, sizes) in [
            ("hash", &hash, &hash_sizes),
            ("write", &write, &write_sizes),
        ] {
            match pieces {
                VsPieces::Uniform(chunk) => case[format!("{key}_chunk")] = json!(chunk),
                VsPieces::Exact(_) => case[format!("{key}_chunks")] = json!(sizes),
            }
        }
        if let Some(second) = second {
            case["second"] = second.json();
        }
        self.emit("combine_stream", case, rc, json.clone(), data.as_deref());
        (rc, json, data)
    }

    /// Convert, as the host calls it; returns the native result.
    fn convert(
        &mut self,
        id: &str,
        options: &'static str,
        from_c: i32,
        input: &Input,
        to_c: i32,
    ) -> (i32, Json, Vec<u8>) {
        let (rc, json, data) =
            match api::convert_bytes(self.engine(options), from_c, &input.bytes(), to_c) {
                Ok((json, data)) => (api::rc::OK, json, Some(data)),
                Err(f) => (f.code, f.to_json(), None),
            };
        let case = json!({"id": id, "engine": options, "from_c": from_c, "data": input.json(), "to_c": to_c});
        let parsed = serde_json::from_str(&json).unwrap();
        self.emit("convert", case, rc, json, data.as_deref());
        (rc, parsed, data.unwrap_or_default())
    }

    /// The host's chunked convert (interface 0.10): feed the pieces (of one
    /// size, or exactly the listed sizes, empty ones included) until the
    /// end or a `complete` answer, then finish; with `after_complete` the
    /// host feeds every piece, each later feed answering `complete` again.
    /// Natively it must equal the whole-input convert.
    #[allow(clippy::too_many_arguments)]
    fn convert_stream(
        &mut self,
        id: &str,
        options: &'static str,
        from_c: i32,
        input: &Input,
        to_c: i32,
        pieces: VsPieces,
        after_complete: bool,
    ) {
        let bytes = input.bytes();
        let sizes = match &pieces {
            VsPieces::Uniform(chunk) => Pieces::Uniform(*chunk).sizes(bytes.len()),
            VsPieces::Exact(sizes) => {
                assert_eq!(sizes.iter().sum::<usize>(), bytes.len(), "{id}: sizes");
                sizes.clone()
            }
        };
        let result = (|| {
            let mut stream = api::convert_stream_new(self.engine(options), from_c, to_c)?;
            let mut complete = false;
            let mut at = 0;
            for size in &sizes {
                let progress = api::convert_stream_feed(&mut stream, &bytes[at..at + size])?;
                at += size;
                if complete {
                    assert!(
                        progress.contains("\"complete\""),
                        "{id}: a feed after the verdict"
                    );
                }
                if progress.contains("\"complete\"") {
                    complete = true;
                    if !after_complete {
                        break;
                    }
                }
            }
            api::convert_stream_finish(stream)
        })();
        let (rc, json, data) = match result {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        let whole = api::convert_bytes(self.engine(options), from_c, &bytes, to_c);
        let whole = match whole {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        assert_eq!(
            (rc, &json, &data),
            (whole.0, &whole.1, &whole.2),
            "{id}: stream != bytes"
        );
        let mut case = json!({"id": id, "engine": options, "from_c": from_c, "data": input.json(), "to_c": to_c});
        match pieces {
            VsPieces::Uniform(chunk) => case["chunk"] = json!(chunk),
            VsPieces::Exact(_) => case["chunks"] = json!(sizes),
        }
        if after_complete {
            case["after_complete"] = json!(true);
        }
        self.emit("convert_stream", case, rc, json, data.as_deref());
    }

    /// An FHGM call, as the host makes it; returns the native document (or
    /// the failure) parsed.
    fn fhgm(
        &mut self,
        id: &str,
        options: &'static str,
        data: &Input,
        predecessors: &[Input],
        contract: i32,
        flags: u32,
    ) -> Json {
        let data_bytes = data.bytes();
        let bytes: Vec<Vec<u8>> = predecessors.iter().map(Input::bytes).collect();
        let views: Vec<&[u8]> = bytes.iter().map(Vec::as_slice).collect();
        let (rc, json) = outcome(api::fhgm_check_models(
            self.engine(options),
            &data_bytes,
            views.as_slice(),
            contract,
            flags,
        ));
        if rc == api::rc::OK {
            // Natively the document is the engine's result, projected
            // independently (the PyO3 dict's keys).
            let native = self.engine(options).fhgm_check_models(
                &data_bytes,
                &views,
                fair_bioheaders_tools::FhgmOptions {
                    enabled: flags & api::FHGM_ENABLED != 0,
                    contract: if contract == api::FHGM_DRAFT {
                        fair_bioheaders_tools::FhgmContract::Draft
                    } else {
                        fair_bioheaders_tools::FhgmContract::Native
                    },
                },
            );
            let doc: Json = serde_json::from_str(&json).unwrap();
            assert_eq!(doc, fhgm_projection(&native), "{id}: document != engine");
            for marker in ["inexact", "divergences"] {
                if doc[marker].as_array().is_some_and(|a| !a.is_empty()) {
                    *self
                        .markers
                        .entry(if marker == "inexact" {
                            "fhgm_inexact"
                        } else {
                            "fhgm_divergences"
                        })
                        .or_default() += 1;
                }
            }
        }
        let case = json!({
            "id": id,
            "engine": options,
            "data": data.json(),
            "predecessors": predecessors.iter().map(Input::json).collect::<Vec<_>>(),
            "contract": contract,
            "flags": flags,
        });
        let parsed = serde_json::from_str(&json).unwrap();
        self.emit("fhgm", case, rc, json, None);
        parsed
    }

    /// A parent-link call, as the host makes it; returns the native
    /// document (or the failure) parsed.
    fn parent_links(
        &mut self,
        id: &str,
        options: &'static str,
        target_c: i32,
        target: &Input,
        parents: &[(Vec<u8>, i32, Input)],
        flags: u32,
    ) -> Json {
        let target_bytes = target.bytes();
        let bytes: Vec<Vec<u8>> = parents.iter().map(|(_, _, b)| b.bytes()).collect();
        let table: Vec<api::Parent<'_>> = parents
            .iter()
            .zip(&bytes)
            .map(|((label, c, _), b)| api::Parent {
                label,
                container: *c,
                bytes: b,
            })
            .collect();
        let (rc, json) = outcome(api::verify_parent_links(
            self.engine(options),
            target_c,
            &target_bytes,
            table.as_slice(),
            flags,
        ));
        let case = json!({
            "id": id,
            "engine": options,
            "target_c": target_c,
            "target": target.json(),
            "parents": parents.iter().map(|(label, c, data)| json!({
                "label_b64": BASE64.encode(label),
                "container": c,
                "data": data.json(),
            })).collect::<Vec<_>>(),
            "flags": flags,
        });
        let parsed = serde_json::from_str(&json).unwrap();
        self.emit("parent_links", case, rc, json, None);
        parsed
    }

    /// Migrate held whole (interface 0.12, `fh_migrate_bytes`); returns
    /// the native result (rc, the document parsed, the output).
    fn migrate(
        &mut self,
        id: &str,
        options: &'static str,
        c: i32,
        input: &Input,
        migrate_options: &str,
    ) -> (i32, Json, Vec<u8>) {
        let (rc, json, data) = match api::migrate_bytes(
            self.engine(options),
            c,
            &input.bytes(),
            migrate_options.as_bytes(),
        ) {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        let case = json!({"id": id, "engine": options, "container": c, "data": input.json(), "migrate_options": migrate_options});
        let parsed = serde_json::from_str(&json).unwrap();
        self.emit("migrate", case, rc, json, data.as_deref());
        (rc, parsed, data.unwrap_or_default())
    }

    /// The host's chunked migrate (interface 0.12): new, pass 1 (the input
    /// in `hash` pieces), its end, then, when it says `write`, pass 2
    /// (`second`, or the input again, in `write` pieces, each fed again
    /// from what it consumed), and finish. The data is every output byte
    /// released, concatenated. Without `second` it must equal the
    /// whole-input migrate natively; with `done`, the document `hash_end`
    /// gave must be the one `finish` gives.
    #[allow(clippy::too_many_arguments)]
    fn migrate_stream(
        &mut self,
        id: &str,
        options: &'static str,
        c: i32,
        input: &Input,
        migrate_options: &str,
        hash: VsPieces,
        write: VsPieces,
        second: Option<&Input>,
    ) -> (i32, String, Option<Vec<u8>>) {
        let bytes = input.bytes();
        let again = second.map_or_else(|| bytes.clone(), Input::bytes);
        let sizes = |pieces: &VsPieces, len: usize| match pieces {
            VsPieces::Uniform(chunk) => Pieces::Uniform(*chunk).sizes(len),
            VsPieces::Exact(sizes) => {
                assert_eq!(sizes.iter().sum::<usize>(), len, "{id}: sizes");
                sizes.clone()
            }
        };
        let (hash_sizes, write_sizes) = (sizes(&hash, bytes.len()), sizes(&write, again.len()));
        let engine = self.engine(options);
        let result: Result<(String, Vec<u8>), Failure> = (|| {
            let mut stream = api::migrate_stream_new(engine, c, migrate_options.as_bytes())?;
            let mut at = 0;
            for size in &hash_sizes {
                stream.expect(api::MigrateCall::Hash)?;
                let progress = api::migrate_stream_hash(&mut stream, &bytes[at..at + size])?;
                assert_eq!(progress, r#"{"progress":"need-more"}"#, "{id}");
                at += size;
            }
            stream.expect(api::MigrateCall::HashEnd)?;
            let end = api::migrate_stream_hash_end(&mut stream)?;
            let end: Json = serde_json::from_str(&end).unwrap();
            let mut output = Vec::new();
            if end["progress"] == "write" {
                let mut at = 0;
                for size in &write_sizes {
                    let mut rest = &again[at..at + size];
                    at += size;
                    loop {
                        stream.expect(api::MigrateCall::Write)?;
                        let (json, data) = api::migrate_stream_write(&mut stream, rest)?;
                        assert!(
                            data.len() < (2 << 20) + 1032 * 1024 + 64 * 1024,
                            "{id}: a write released {} bytes",
                            data.len()
                        );
                        output.extend_from_slice(&data);
                        let progress: Json = serde_json::from_str(&json).unwrap();
                        assert_eq!(progress["progress"], "need-more", "{id}");
                        let consumed = progress["consumed"].as_u64().unwrap() as usize;
                        assert!(rest.is_empty() || consumed > 0, "{id}: no progress");
                        rest = &rest[consumed..];
                        if rest.is_empty() {
                            break;
                        }
                    }
                }
            } else {
                assert_eq!(end["progress"], "done", "{id}");
            }
            stream.expect(api::MigrateCall::Finish)?;
            let (json, data) = api::migrate_stream_finish(stream)?;
            if end["progress"] == "done" {
                let finished: Json = serde_json::from_str(&json).unwrap();
                assert_eq!(end["document"], finished, "{id}: done's document");
                assert!(data.is_empty(), "{id}");
            }
            output.extend_from_slice(&data);
            Ok((json, output))
        })();
        let (rc, json, data) = match result {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        if second.is_none() {
            let whole = match api::migrate_bytes(engine, c, &bytes, migrate_options.as_bytes()) {
                Ok((json, data)) => (api::rc::OK, json, Some(data)),
                Err(f) => (f.code, f.to_json(), None),
            };
            assert_eq!(
                (rc, &json, &data),
                (whole.0, &whole.1, &whole.2),
                "{id}: the chunked migrate differs from the whole-input one"
            );
        }
        let mut case = json!({"id": id, "engine": options, "container": c, "data": input.json(), "migrate_options": migrate_options});
        for (key, pieces, sizes) in [
            ("hash", &hash, &hash_sizes),
            ("write", &write, &write_sizes),
        ] {
            match pieces {
                VsPieces::Uniform(chunk) => case[format!("{key}_chunk")] = json!(chunk),
                VsPieces::Exact(_) => case[format!("{key}_chunks")] = json!(sizes),
            }
        }
        if let Some(second) = second {
            case["second"] = second.json();
        }
        self.emit("migrate_stream", case, rc, json.clone(), data.as_deref());
        (rc, json, data)
    }

    /// The ledger merge (interface 0.12, `fh_migrate_ledger_merge`).
    fn ledger_merge(&mut self, id: &str, ledger: &[u8], entry: &[u8]) -> (i32, String, Vec<u8>) {
        let (rc, json, data) = match api::ledger_merge(self.engine(DEFAULT), ledger, entry) {
            Ok((json, data)) => (api::rc::OK, json, Some(data)),
            Err(f) => (f.code, f.to_json(), None),
        };
        let case = json!({"id": id, "engine": DEFAULT, "ledger": Input::Bytes(ledger.to_vec()).json(), "entry": Input::Bytes(entry.to_vec()).json()});
        self.emit("ledger_merge", case, rc, json.clone(), data.as_deref());
        (rc, json, data.unwrap_or_default())
    }

    fn receipt(&self, corpora: &[(&str, usize)]) -> Json {
        json!({
            "harness": "fair-bioheaders-tools-wasm tests/parity_cases.rs (native)",
            "engineVersion": Engine::version(),
            "wasmInterface": format!("{}.{}", api::WASM_INTERFACE.0, api::WASM_INTERFACE.1),
            "cases": self.ids.len(),
            "byCall": self.count,
            "divergenceMarkers": self.markers,
            "corpora": corpora.iter().map(|(l, n)| json!({"corpus": l, "files": n})).collect::<Vec<_>>(),
            "ciRunId": std::env::var("GITHUB_RUN_ID").ok(),
        })
    }
}

/// How a chunked case splits its input.
#[derive(Clone)]
enum Pieces {
    /// Pieces of one size.
    Uniform(usize),
    /// Pieces of these sizes, then the rest.
    Listed(Vec<usize>),
}

impl Pieces {
    /// The piece sizes over `len` bytes (no empty piece; none for empty
    /// input).
    fn sizes(&self, len: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut left = len;
        match self {
            Pieces::Uniform(chunk) => {
                while left > 0 {
                    let n = left.min(*chunk);
                    out.push(n);
                    left -= n;
                }
            }
            Pieces::Listed(sizes) => {
                for &n in sizes {
                    let n = n.min(left);
                    if n > 0 {
                        out.push(n);
                        left -= n;
                    }
                }
                if left > 0 {
                    out.push(left);
                }
            }
        }
        out
    }
}

/// The pieces of a chunked vitalStats case.
enum VsPieces {
    /// Pieces of one size (case field `chunk`).
    Uniform(usize),
    /// Exactly these sizes, summing to the input's length; empty pieces are
    /// fed too (case field `chunks`).
    Exact(Vec<usize>),
}

/// Seeded random cuts of `len` bytes into pieces, some empty (xorshift64).
fn seeded_cuts(seed: u64, len: usize, count: usize) -> Vec<usize> {
    let mut x = seed | 1;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut cuts: Vec<usize> = (0..count)
        .map(|_| (next() % (len as u64 + 1)) as usize)
        .collect();
    let again = cuts[(next() % count as u64) as usize];
    cuts.extend([again, 0, len]);
    sizes_at(len, &cuts)
}

/// The piece sizes of `len` bytes cut at `cuts` (any order; a repeated cut
/// gives an empty piece).
fn sizes_at(len: usize, cuts: &[usize]) -> Vec<usize> {
    let mut cuts: Vec<usize> = cuts.iter().map(|c| (*c).min(len)).collect();
    cuts.sort_unstable();
    let mut sizes = Vec::new();
    let mut at = 0;
    for c in cuts {
        sizes.push(c - at);
        at = c;
    }
    sizes.push(len - at);
    sizes
}

/// `count` piece sizes from 1 to `max` bytes, from a fixed seed (xorshift64),
/// so the cases are the same on every run.
fn seeded_sizes(seed: u64, count: usize, max: u64) -> Vec<usize> {
    let mut x = seed;
    (0..count)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % max + 1) as usize
        })
        .collect()
}

/// A reader that returns `size` bytes per read, so `strip_reader` sees the
/// same chunks as the push-mode stream.
/// The most one strip stream feed may release: the 1 MiB budget plus one
/// input step (`Stripper::MAX_STEP_OUTPUT`).
const BOUND: usize = fair_bioheaders_tools::Stripper::DEFAULT_OUTPUT_BUDGET
    + fair_bioheaders_tools::Stripper::MAX_STEP_OUTPUT;

/// A reader returning the strip stream's input steps: each chunk of `size`
/// bytes in steps of `step` (1 KiB for gzip, 64 KiB otherwise).
struct Steps<'a> {
    data: &'a [u8],
    size: usize,
    step: usize,
    left_in_chunk: usize,
}

impl std::io::Read for Steps<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.left_in_chunk == 0 {
            self.left_in_chunk = self.data.len().min(self.size);
        }
        let n = self.left_in_chunk.min(self.step).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        self.left_in_chunk -= n;
        Ok(n)
    }
}

/// A successful chunked strip's document must be `strip_bytes`'s: the same
/// summary and payload as the whole input.
fn strip_bytes_json(
    engine: &Engine,
    c: i32,
    bytes: &[u8],
    payload: &[u8],
    summary: &fair_bioheaders_tools::StripSummary,
) -> String {
    let (json, whole) = api::strip_bytes(engine, c, bytes).unwrap();
    assert_eq!(whole, payload, "stream payload != strip_bytes payload");
    assert_eq!(whole.len() as u64, summary.payload_bytes);
    json
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn engine_corpus() -> PathBuf {
    repo_root().join("crates/fair-bioheaders-tools/tests/corpus")
}

/// A manifest path: `{CORP}/spec-34bbe21a/...`, `{CORP}/spec-v060/...` or
/// `{REPO}/...`. `None` for anything else (files outside the checkouts).
fn resolve(rel: &str) -> Option<PathBuf> {
    let path = if let Some(r) = rel.strip_prefix("{REPO}/") {
        repo_root().join(r)
    } else {
        let r = rel.strip_prefix("{CORP}/")?;
        let (dir, rest) = r.split_once('/')?;
        let env = match dir {
            "spec-34bbe21a" => "FH_SPEC_34BBE21A",
            "spec-v060" => "FH_SPEC_V060",
            _ => return None,
        };
        PathBuf::from(std::env::var_os(env)?).join(rest)
    };
    path.exists().then_some(path)
}

fn load(name: &str) -> Json {
    serde_json::from_slice(&std::fs::read(engine_corpus().join(name)).unwrap()).unwrap()
}

/// `FH_C_*` of a conformance format, by file name for metadata.
fn format_container(format: &str, file: &str) -> i32 {
    match format {
        "fasta" | "fhr" | "fht" if file.ends_with(".json") => 6,
        "fasta" | "fhr" | "fht" if file.ends_with(".yaml") || file.ends_with(".yml") => 5,
        "fasta" | "fhr" | "fht" => 1,
        "fhp-fasta" => 2,
        "gfa" => 3,
        "fhgff3" | "gff3" => 4,
        _ => 0,
    }
}

#[test]
fn wasm_parity_cases() {
    // A missing corpus fails (FH_ALLOW_MISSING_CORPUS=1 locally only).
    let Some(spec_current) = corpus::locate(&C_SOURCE) else {
        return;
    };
    let Some(spec_frozen) = corpus::locate(&C_FROZEN) else {
        return;
    };
    let mut cases = Cases::new();
    let mut corpora = Vec::new();

    // --- conformance suites: verify and validate, whole and chunked.
    let suites: [(&Pin, &Path, &str, &str); 4] = [
        (&C_FROZEN, &spec_frozen, "vectors", "conformance"),
        (&C_SOURCE, &spec_current, "vectors", "conformance"),
        (&C_FHT, &spec_current, "vectors", "conformance/fht-v0.7.0"),
        (
            &C_POLICY,
            &spec_current,
            "cases",
            "conformance/reader-policy",
        ),
    ];
    let mut byte_by_byte = 0;
    for (pin, root, key, base) in suites {
        let manifest = corpus::manifest(root, pin);
        let mut files = 0;
        for vector in manifest[key].as_array().unwrap() {
            // Every vector of a pinned manifest runs: one without a file, or
            // whose file is missing, is a failure, never a skip.
            let (Some(file), Some(vid)) = (vector["file"].as_str(), vector["id"].as_str()) else {
                panic!("{}: a vector without a file or id: {vector}", pin.label);
            };
            let path = root.join(base).join(file);
            assert!(
                path.is_file(),
                "{}: {} is missing",
                pin.label,
                path.display()
            );
            files += 1;
            let input = Input::Path(path);
            let format = vector["format"].as_str().unwrap_or("");
            let c = format_container(format, file);
            let options = if pin.label == "C-FHT" {
                FHT_LANE
            } else {
                DEFAULT
            };
            for op in [1, 0] {
                for container in BTreeSet::from([c, 0]) {
                    let id = format!("{}/{vid}/op{op}/c{container}", pin.label);
                    cases.verify(&id, options, op, container, &input);
                }
                cases.stream(
                    &format!("{}/{vid}/op{op}/stream61", pin.label),
                    options,
                    op,
                    c,
                    61,
                    &input,
                );
            }
            if byte_by_byte < 12 {
                byte_by_byte += 1;
                cases.stream(
                    &format!("{}/{vid}/op1/stream1", pin.label),
                    options,
                    1,
                    c,
                    1,
                    &input,
                );
            }
            if pin.label == "C-SOURCE" {
                cases.verify(&format!("{}/{vid}/narrow", pin.label), NARROW, 1, c, &input);
                cases.verify(
                    &format!("{}/{vid}/test-narrow", pin.label),
                    TEST_NARROW,
                    1,
                    c,
                    &input,
                );
            }
        }
        assert_eq!(files, pin.count, "{}: not every vector ran", pin.label);
        corpora.push((pin.label, files));
    }

    // --- every header-report entry, with its genome.
    let manifest = load("gff3-header-report-parity.json");
    let label = manifest["reference"]["target_label"]
        .as_str()
        .unwrap()
        .to_owned();
    let entries = manifest["entries"].as_array().unwrap();
    for (i, entry) in entries.iter().enumerate() {
        let name = entry["target"].as_str().unwrap();
        let digest = entry["target_sha256"].as_str().unwrap();
        let target = if entry["embedded"].as_bool() == Some(true) {
            Input::Bytes(
                BASE64
                    .decode(manifest["files"][digest].as_str().unwrap().as_bytes())
                    .unwrap(),
            )
        } else {
            Input::Path(resolve(name).unwrap_or_else(|| panic!("unresolvable {name}")))
        };
        assert_eq!(corpus::sha256_hex(&target.bytes()), digest, "{name}: drift");
        let genome = entry["genome"].as_str().map(|g| {
            let bytes = BASE64
                .decode(manifest["genomes"][g].as_str().unwrap().as_bytes())
                .unwrap();
            (g, api::container_for_name(g), Input::Bytes(bytes))
        });
        let id = format!("header-report/{i}");
        cases.header_report(
            &id,
            &label,
            &target,
            genome.as_ref().map(|(l, c, b)| (*l, *c, b)),
        );
    }
    corpora.push(("gff3-header-report-parity", entries.len()));

    // --- every strip entry.
    let manifest = load("strip-parity.json");
    let entries = manifest["entries"].as_array().unwrap();
    for (i, entry) in entries.iter().enumerate() {
        let file = entry["file"].as_str().unwrap();
        let path = resolve(file).unwrap_or_else(|| panic!("unresolvable {file}"));
        let c = match entry["kind"].as_str().unwrap() {
            "gfa" => 3,
            "gff3" => 4,
            _ => 1,
        };
        let input = Input::Path(path);
        cases.strip(&format!("strip/{i}"), c, &input);
        cases.strip(&format!("strip/{i}/auto"), 0, &input);
        // Chunked: byte by byte, small odd sizes, a line-ish size and a
        // whole-buffer size with the explicit container; byte by byte and
        // 61 with auto (container sniffing across chunks).
        for chunk in [1, 2, 3, 7, 61, 65536] {
            cases.strip_stream(&format!("strip-stream/{i}/c{chunk}"), c, chunk, &input);
        }
        for chunk in [1, 61] {
            cases.strip_stream(&format!("strip-stream/{i}/auto/c{chunk}"), 0, chunk, &input);
        }
    }
    corpora.push(("strip-parity", entries.len()));

    // --- SeqCol and vitalStats inputs: verify, SeqCol (whole, and chunked
    // at 61 bytes and 64 KiB, and byte by byte for inputs under 2 KiB) and
    // vitalStats. Every entry's input runs once per manifest (deduplicated
    // by content): files, inline `input_base64` and `input_repeat` recipes
    // (gzip and BGZF built as the engine's seqcol tests build them). The
    // manifests' expected values are the engine tests' (seqcol_parity.rs,
    // vitalstats_parity.rs); here the module must give the native bytes.
    for name in ["seqcol-parity.json", "vitalstats-parity.json"] {
        let manifest = load(name);
        let mut seen = BTreeSet::new();
        for (i, entry) in manifest["entries"].as_array().unwrap().iter().enumerate() {
            let input = if let Some(file) = entry["file"].as_str() {
                let path = resolve(file).unwrap_or_else(|| panic!("{name}: unresolvable {file}"));
                let input = Input::Path(path);
                assert_eq!(
                    Some(corpus::sha256_hex(&input.bytes()).as_str()),
                    entry["sha256"].as_str(),
                    "{name}: {file}: drift"
                );
                input
            } else if let Some(data) = entry["input_base64"].as_str() {
                Input::Bytes(BASE64.decode(data.as_bytes()).unwrap())
            } else if let Some(recipe) = entry.get("input_repeat") {
                let b64 = |k: &str| {
                    BASE64
                        .decode(recipe[k].as_str().unwrap().as_bytes())
                        .unwrap()
                };
                let mut data = b64("head");
                data.extend(b64("unit").repeat(recipe["times"].as_u64().unwrap() as usize));
                data.extend(b64("tail"));
                Input::Bytes(match recipe["compression"].as_str() {
                    None => data,
                    Some("gzip") => gzip(&data),
                    Some("bgzf") => bgzf(&data, 65280),
                    Some(other) => panic!("{name}: entry {i}: unknown compression {other}"),
                })
            } else {
                panic!("{name}: entry {i} has no input");
            };
            let sha = corpus::sha256_hex(&input.bytes());
            if seen.insert(sha.clone()) {
                cases.verify(&format!("{name}/{sha}"), DEFAULT, 1, 0, &input);
                cases.seqcol(&format!("seqcol/{name}/{sha}"), &input);
                cases.vital_stats(&format!("vital-stats/{name}/{sha}"), &input);
                let len = input.bytes().len();
                let mut chunks = vec![61, 65_536];
                if len < 2048 {
                    chunks.insert(0, 1);
                }
                for chunk in chunks.iter().copied() {
                    cases.seqcol_stream(
                        &format!("seqcol-stream/{name}/{sha}/c{chunk}"),
                        chunk,
                        &input,
                    );
                    cases.vital_stats_stream(
                        &format!("vital-stats-stream/{name}/{sha}/c{chunk}"),
                        DEFAULT,
                        VsPieces::Uniform(chunk),
                        false,
                        &input,
                    );
                }
                let n = seen.len() as u64;
                if n % 4 == 0 {
                    cases.vital_stats_stream(
                        &format!("vital-stats-stream/{name}/{sha}/seeded"),
                        DEFAULT,
                        VsPieces::Exact(seeded_cuts(n, len, 9)),
                        false,
                        &input,
                    );
                }
                // Header-bearing inputs under narrow header limits and a
                // small in-memory limit, whole and chunked.
                if n % 2 == 0 && input.bytes().starts_with(b";") {
                    for options in [NARROW, SMALL_MEMORY] {
                        let tag = if options == NARROW {
                            "narrow"
                        } else {
                            "small-memory"
                        };
                        cases.vital_stats_stream(
                            &format!("vital-stats-stream/{name}/{sha}/{tag}"),
                            options,
                            VsPieces::Uniform(61),
                            false,
                            &input,
                        );
                    }
                }
            }
        }
        corpora.push((name, seen.len()));
    }
    vital_stats_stream_cases(&mut cases);

    // --- every combine and convert entry. Each success must give the
    // reference's output (its SHA-256 and the stamped checksum) natively
    // before it is written, and each error a rejection. A plain sequence is
    // also combined gzip- and BGZF-compressed (the output is plain, so it is
    // the same), and the successes run again under narrow limits; the
    // metadata files are converted again under a 512-byte metadata_bytes.
    let writer_c = |format: &str| match format {
        "yaml" => 5,
        "json" => 6,
        "fasta" => 1,
        "gfa" => 3,
        "gff3" => 4,
        other => panic!("unknown format {other}"),
    };
    let corpus_input = |rel: &str, digest: &str| {
        let path = resolve(rel).unwrap_or_else(|| panic!("unresolvable {rel}"));
        let input = Input::Path(path);
        assert_eq!(corpus::sha256_hex(&input.bytes()), digest, "{rel}: drift");
        input
    };
    let manifest = load("combine-parity.json");
    let entries = manifest["entries"].as_array().unwrap();
    let mut written = 0;
    for (i, entry) in entries.iter().enumerate() {
        let s = |k: &str| entry[k].as_str().unwrap();
        let metadata = corpus_input(s("metadata"), s("metadata_sha256"));
        let sequence = corpus_input(s("sequence"), s("sequence_sha256"));
        let (meta_c, seq_c) = (writer_c(s("metadata_format")), writer_c(s("kind")));
        let id = format!("combine/{i}");
        let (rc, json, data) = cases.combine(&id, DEFAULT, meta_c, &metadata, seq_c, &sequence);
        assert_eq!(rc, api::rc::OK, "{id}: {json}");
        combine_stream_entry(&mut cases, i, meta_c, &metadata, seq_c, &sequence);
        if entry.get("error").is_some() {
            assert_eq!(json["status"], "rejected", "{id}: expected a rejection");
            continue;
        }
        assert_eq!(json["status"], "written", "{id}: {json}");
        assert_eq!(
            corpus::sha256_hex(&data),
            s("output_sha256"),
            "{id}: output"
        );
        assert_eq!(json["checksum"], s("checksum"), "{id}: checksum");
        assert_eq!(json["output_bytes"], data.len(), "{id}: output_bytes");
        written += 1;
        let plain = sequence.bytes();
        if !plain.starts_with(&[0x1f, 0x8b]) {
            for (kind, packed) in [("gzip", gzip(&plain)), ("bgzf", bgzf(&plain, 4096))] {
                let id = format!("combine/{i}/{kind}");
                let (rc, json2, data2) = cases.combine(
                    &id,
                    DEFAULT,
                    meta_c,
                    &metadata,
                    seq_c,
                    &Input::Bytes(packed),
                );
                assert_eq!((rc, &json2, &data2), (rc, &json, &data), "{id}");
            }
        }
        cases.combine(
            &format!("combine/{i}/narrow"),
            NARROW,
            meta_c,
            &metadata,
            seq_c,
            &sequence,
        );
    }
    assert_eq!(written, COMBINE_WRITTEN, "combine successes");
    corpora.push(("combine-parity", entries.len()));
    let manifest = load("convert-parity.json");
    let entries = manifest["entries"].as_array().unwrap();
    let mut written = 0;
    for (i, entry) in entries.iter().enumerate() {
        let s = |k: &str| entry[k].as_str().unwrap();
        let input = corpus_input(s("input"), s("input_sha256"));
        let (from_c, to_c) = (writer_c(s("input_format")), writer_c(s("output_format")));
        let id = format!("convert/{i}");
        let (rc, json, data) = cases.convert(&id, DEFAULT, from_c, &input, to_c);
        assert_eq!(rc, api::rc::OK, "{id}: {json}");
        convert_stream_entry(&mut cases, i, from_c, &input, to_c);
        if from_c >= 5 {
            cases.convert(
                &format!("convert/{i}/small-metadata"),
                SMALL_METADATA,
                from_c,
                &input,
                to_c,
            );
        }
        if entry.get("error").is_some() {
            assert_eq!(json["status"], "rejected", "{id}: expected a rejection");
            continue;
        }
        assert_eq!(json["status"], "written", "{id}: {json}");
        assert_eq!(
            corpus::sha256_hex(&data),
            s("output_sha256"),
            "{id}: output"
        );
        assert_eq!(json["checksum"], Json::Null, "{id}: checksum");
        written += 1;
        cases.convert(&format!("convert/{i}/narrow"), NARROW, from_c, &input, to_c);
    }
    assert_eq!(written, CONVERT_WRITTEN, "convert successes");
    corpora.push(("convert-parity", entries.len()));

    // --- engine options, argument failures and genome names.
    for (i, options) in [
        "",
        TEST_NARROW,
        NARROW,
        FHT_LANE,
        r#"{"raise_limits":{"yaml_depth":256}}"#,
        r#"{"profile":"no-such-profile"}"#,
        r#"{"limits":{"no_such_limit":1}}"#,
        r#"{"limits":{"header_bytes":-1}}"#,
        r#"{"draft_lanes":["no-such-lane"]}"#,
        r#"{"unknown":1}"#,
        "[]",
        "not json",
    ]
    .into_iter()
    .enumerate()
    {
        // A successful engine_new's result is the engine's info.
        let (rc, json) = outcome(api::engine_new(options.as_bytes()).and_then(|e| api::info(&e)));
        let case = json!({"id": format!("engine/{i}"), "options": options});
        cases.emit("engine_new", case, rc, json, None);
    }
    // The engine cases of the cross-binding table (its migrate cases are in
    // `migrate_cases`).
    let table = binding_table::data("cases.json");
    for case in table["engine"].as_array().unwrap() {
        let options = match case["text"].as_str() {
            Some(text) => text.to_owned(),
            None => case["options"].to_string(),
        };
        let (rc, json) = outcome(api::engine_new(options.as_bytes()).and_then(|e| api::info(&e)));
        let id = format!("engine/table/{}", case["name"].as_str().unwrap());
        let case = json!({"id": id, "options": options});
        cases.emit("engine_new", case, rc, json, None);
    }
    let sample =
        Input::Bytes(b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.4.0\n>s\nACGT\n".to_vec());
    for (i, (op, c)) in [(2, 0), (-1, 0), (1, 7), (1, -1), (0, 99)]
        .into_iter()
        .enumerate()
    {
        cases.verify(&format!("bad-args/verify/{i}"), DEFAULT, op, c, &sample);
    }
    cases.strip("bad-args/strip/metadata", 5, &sample);
    cases.strip("bad-args/strip/unknown", 42, &sample);
    cases.strip_stream("bad-args/strip-stream/metadata", 5, 61, &sample);
    cases.strip_stream("bad-args/strip-stream/unknown", 42, 61, &sample);
    cases.strip_stream("empty/strip-stream", 1, 61, &Input::Bytes(Vec::new()));
    cases.strip_stream("empty/strip-stream/auto", 0, 61, &Input::Bytes(Vec::new()));
    // A gzip input whose late header line arrives after payload was
    // released, so the rejection's written_bytes is not 0.
    let late = gzip(b";~a: b\n>s\nACGTACGTACGTACGTACGTACGTACGTACGT\nACGT\n;~late: x\n>t\nA\n");
    for chunk in [1, 5, 4096] {
        cases.strip_stream(
            &format!("late-header/gzip/c{chunk}"),
            1,
            chunk,
            &Input::Bytes(late.clone()),
        );
    }
    // A truncated and a corrupt (CRC) gzip: the whole payload is released
    // before `finish` rejects the input.
    let body = gzip(&[b";~a: b\n>s\n".as_slice(), &b"ACGT\n".repeat(20_000)].concat());
    let truncated = body[..body.len() - 4].to_vec();
    let mut bad_crc = body.clone();
    let at = bad_crc.len() - 8;
    bad_crc[at..at + 4].copy_from_slice(&[0; 4]);
    for (name, data) in [("truncated", truncated), ("bad-crc", bad_crc)] {
        for chunk in [100, 65_536] {
            cases.strip_stream(
                &format!("gzip-{name}/c{chunk}"),
                0,
                chunk,
                &Input::Bytes(data.clone()),
            );
        }
    }
    // A highly compressible gzip (8 MiB of N lines): a 64 KiB chunk releases
    // far more than one feed's budget, so the host feeds each chunk's rest
    // again.
    let mut ns = b";~a: b\n>chr\n".to_vec();
    for _ in 0..(8 << 20) / 81 {
        ns.extend_from_slice(&[b'N'; 80]);
        ns.push(b'\n');
    }
    let ns = gzip_best(&ns);
    for (chunk, c) in [(65_536, 1), (65_536, 0), (7, 1)] {
        cases.strip_stream(
            &format!("high-ratio/gzip/c{c}/chunk{chunk}"),
            c,
            chunk,
            &Input::Bytes(ns.clone()),
        );
    }
    cases.stream("bad-args/stream/op", DEFAULT, 9, 0, 61, &sample);
    cases.header_report(
        "bad-args/header-report/genome-c",
        "x.gff3",
        &sample,
        Some(("g.fa", 5, &sample)),
    );
    cases.header_report(
        "bad-args/header-report/genome-c-auto",
        "x.gff3",
        &sample,
        Some(("g.fa", 0, &sample)),
    );
    cases.header_report(
        "header-report/unsupported-genome",
        "x.gff3",
        &sample,
        Some(("g.txt", -1, &sample)),
    );
    cases.verify("empty/verify", DEFAULT, 1, 0, &Input::Bytes(Vec::new()));
    cases.seqcol("empty/seqcol", &Input::Bytes(Vec::new()));
    cases.seqcol_stream("empty/seqcol-stream", 61, &Input::Bytes(Vec::new()));
    cases.vital_stats("empty/vital-stats", &Input::Bytes(Vec::new()));
    cases.vital_stats_stream(
        "empty/vital-stats-stream",
        DEFAULT,
        VsPieces::Uniform(61),
        false,
        &Input::Bytes(Vec::new()),
    );
    cases.vital_stats_stream(
        "empty/vital-stats-stream/empty-chunks",
        DEFAULT,
        VsPieces::Exact(vec![0, 0, 0]),
        false,
        &Input::Bytes(Vec::new()),
    );
    // A late header line after a data error: the framing rejection wins,
    // however the input is split; a highly compressible gzip, fed as one
    // chunk, digests in bounded steps.
    let late_after_bad = b";~a: b\n>s\nAC\xff\n;~late: x\n".to_vec();
    cases.seqcol(
        "seqcol/late-after-non-utf8",
        &Input::Bytes(late_after_bad.clone()),
    );
    for chunk in [1, 9, 4096] {
        cases.seqcol_stream(
            &format!("seqcol-stream/late-after-non-utf8/c{chunk}"),
            chunk,
            &Input::Bytes(late_after_bad.clone()),
        );
    }
    cases.seqcol_stream(
        "seqcol-stream/high-ratio/gzip",
        ns.len(),
        &Input::Bytes(ns.clone()),
    );
    // Splits at seeded random offsets: plain and gzip, a late header line,
    // a lone CR, multi-byte characters and the high-ratio gzip.
    let records = [
        b";~a: b\n;~c: d\n>s1 first\nACGT acgt\t \r\n>s\xc3\xa9 x\nNNNN\n\n>s3\nAC\rGT\n"
            .as_slice(),
        b";~a: b\n>s\nACGT\n;~late: x\n>t\nA\n",
    ];
    for (i, input) in records.iter().enumerate() {
        for (kind, data) in [("plain", input.to_vec()), ("gzip", gzip(input))] {
            for seed in [1, 2, 3] {
                cases.seqcol_pieces(
                    &format!("seqcol-stream/seeded/{i}/{kind}/s{seed}"),
                    DEFAULT,
                    Pieces::Listed(seeded_sizes(seed, data.len(), 9)),
                    false,
                    &Input::Bytes(data.clone()),
                );
            }
        }
    }
    cases.seqcol_pieces(
        "seqcol-stream/seeded/high-ratio",
        DEFAULT,
        Pieces::Listed(seeded_sizes(4, 64, 8192)),
        false,
        &Input::Bytes(ns.clone()),
    );
    // Feeding on after a rejection: every later feed answers `rejected`,
    // and finish gives the rejection.
    let rejected_early = b";~a: b\n>s\nAC\n;~late: x\n>t\nACGT\nACGT\nACGT\n".to_vec();
    for chunk in [3, 16] {
        cases.seqcol_pieces(
            &format!("seqcol-stream/after-rejected/c{chunk}"),
            DEFAULT,
            Pieces::Uniform(chunk),
            true,
            &Input::Bytes(rejected_early.clone()),
        );
    }
    // A lowered seqcol_memory_bytes or in_memory_decompressed_bytes (64 KiB each):
    // a gzip of one huge name and a gzip of many records (over the SeqCol
    // collection limit, seqcol_memory_bytes; computed under the other), and FHR
    // header lines over the framer's retained-header limit,
    // in_memory_decompressed_bytes (whose message must not depend on the
    // split: verify, stream and SeqCol).
    let mut name = b">".to_vec();
    name.resize(1 << 20, b'a');
    name.extend_from_slice(b"\nACGT\n");
    let many = b">r\nA\n".repeat(2_000);
    let mut header = Vec::new();
    for i in 0..600 {
        header.extend_from_slice(format!(";~key{i}: {}\n", "v".repeat(40)).as_bytes());
    }
    header.extend_from_slice(b">s\nACGT\n");
    for (small, options) in [
        ("small-memory", SMALL_MEMORY),
        ("small-seqcol", SMALL_SEQCOL),
    ] {
        for (label, data) in [
            ("name", gzip(&name)),
            ("records", gzip(&many)),
            ("records-plain", many.clone()),
            ("header", header.clone()),
            ("header-gzip", gzip(&header)),
        ] {
            let input = Input::Bytes(data);
            cases.seqcol_with(&format!("seqcol/{small}/{label}"), options, &input);
            for chunk in [7, 4096] {
                cases.seqcol_pieces(
                    &format!("seqcol-stream/{small}/{label}/c{chunk}"),
                    options,
                    Pieces::Uniform(chunk),
                    false,
                    &input,
                );
            }
            cases.seqcol_pieces(
                &format!("seqcol-stream/{small}/{label}/seeded"),
                options,
                Pieces::Listed(seeded_sizes(5, 4096, 4096)),
                false,
                &input,
            );
        }
    }
    for (label, data) in [("header", header.clone()), ("header-gzip", gzip(&header))] {
        let input = Input::Bytes(data);
        cases.verify(&format!("small-memory/{label}"), SMALL_MEMORY, 1, 1, &input);
        for chunk in [7, 61, 4096] {
            cases.stream(
                &format!("small-memory/{label}/stream/c{chunk}"),
                SMALL_MEMORY,
                1,
                1,
                chunk,
                &input,
            );
        }
    }
    cases.strip("empty/strip", 1, &Input::Bytes(Vec::new()));
    // Combine and convert: argument failures (the containers are checked
    // before anything is read), empty inputs, a high-ratio gzip sequence
    // (8 MiB of N lines, held whole), gzip sequences that are truncated,
    // corrupt or have a late header line, and metadata that is not UTF-8,
    // not an object or not YAML.
    // A YAML record that combines with a FASTA (the first such success of
    // combine-parity.json).
    let yaml = load("combine-parity.json")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| {
            e["metadata_format"] == "yaml" && e["kind"] == "fasta" && e.get("error").is_none()
        })
        .map(|e| {
            Input::Bytes(Input::Path(resolve(e["metadata"].as_str().unwrap()).unwrap()).bytes())
        })
        .unwrap();
    let fasta = Input::Bytes(b";~a: b\n>s\nACGT\n".to_vec());
    let empty = Input::Bytes(Vec::new());
    for (i, (meta_c, seq_c)) in [
        (0, 1),
        (-1, 1),
        (7, 1),
        (5, 0),
        (5, 5),
        (5, 6),
        (5, 42),
        (5, -1),
    ]
    .into_iter()
    .enumerate()
    {
        cases.combine(
            &format!("bad-args/combine/{i}"),
            DEFAULT,
            meta_c,
            &yaml,
            seq_c,
            &fasta,
        );
    }
    for (i, (from_c, to_c)) in [(0, 6), (5, 0), (42, 6), (5, 42), (-1, 6), (5, -1)]
        .into_iter()
        .enumerate()
    {
        cases.convert(
            &format!("bad-args/convert/{i}"),
            DEFAULT,
            from_c,
            &yaml,
            to_c,
        );
    }
    for (meta_c, seq_c) in [(5, 1), (6, 3), (1, 1), (4, 4)] {
        let id = format!("empty/combine/{meta_c}-{seq_c}");
        cases.combine(&id, DEFAULT, meta_c, &empty, seq_c, &empty);
        cases.combine(
            &format!("{id}/metadata"),
            DEFAULT,
            meta_c,
            &yaml,
            seq_c,
            &empty,
        );
    }
    for (from_c, to_c) in [(5, 6), (6, 5), (1, 3), (4, 1)] {
        cases.convert(
            &format!("empty/convert/{from_c}-{to_c}"),
            DEFAULT,
            from_c,
            &empty,
            to_c,
        );
    }
    let good = cases.combine("combine/inline/plain", DEFAULT, 5, &yaml, 1, &fasta);
    for (label, data) in [
        ("high-ratio", ns.clone()),
        ("late-header", late.clone()),
        ("truncated", body[..body.len() - 4].to_vec()),
        ("bad-crc", {
            let mut b = body.clone();
            let at = b.len() - 8;
            b[at..at + 4].copy_from_slice(&[0; 4]);
            b
        }),
    ] {
        cases.combine(
            &format!("combine/gzip/{label}"),
            DEFAULT,
            5,
            &yaml,
            1,
            &Input::Bytes(data),
        );
    }
    // A stamped file restamps to itself, from the module's own output.
    let stamped = Input::Bytes(good.2.clone());
    let (_, again, data) =
        cases.combine("combine/inline/restamp", DEFAULT, 1, &stamped, 1, &stamped);
    assert_eq!(
        (again["status"].as_str(), data),
        (Some("written"), good.2.clone())
    );
    combine_stream_cases(&mut cases, &yaml, &stamped, &ns);
    convert_stream_cases(&mut cases, &yaml, &stamped, &ns);
    for (label, meta) in [
        ("not-utf8", b"schema: \xff\n".to_vec()),
        ("not-object", b"- a\n- b\n".to_vec()),
        ("not-yaml", b"a: [\n".to_vec()),
    ] {
        let meta = Input::Bytes(meta);
        cases.combine(
            &format!("combine/metadata/{label}"),
            DEFAULT,
            5,
            &meta,
            1,
            &fasta,
        );
        cases.convert(&format!("convert/metadata/{label}"), DEFAULT, 5, &meta, 6);
    }
    cases.convert(
        "convert/gzip/high-ratio",
        DEFAULT,
        1,
        &Input::Bytes(ns.clone()),
        5,
    );
    cases.convert(
        "convert/gzip/late-header",
        DEFAULT,
        1,
        &Input::Bytes(late.clone()),
        5,
    );
    cases.convert("convert/inline/stamped", DEFAULT, 1, &stamped, 6);
    for (i, name) in [
        "a.fa",
        "a.FASTA.gz",
        "dir/x.gff3.bgz",
        "x.gfa",
        "x.txt",
        "",
        ".fa",
        "a/b/",
        "x.fa.gz.gz",
    ]
    .into_iter()
    .enumerate()
    {
        let case = json!({"id": format!("container-for-name/{i}"), "name": name});
        cases.emit(
            "container_for_name",
            case,
            api::rc::OK,
            api::container_for_name(name).to_string(),
            None,
        );
    }

    // --- the limit order (Tools#319).
    limit_order_cases(&mut cases);

    // --- parent links (rule C3).
    let pl = parent_link_cases(&mut cases, &spec_current);
    corpora.extend(pl);

    // --- FHGM model checks.
    let fhgm = fhgm_cases(&mut cases);
    corpora.extend(fhgm);

    // --- migrate (interface 0.12).
    migrate_cases(
        &mut cases,
        &[(&C_FROZEN, &spec_frozen), (&C_SOURCE, &spec_current)],
    );

    // Every corpus contributes exactly its pinned number of inputs: a
    // shrinking (or silently skipped) corpus is a failure. Update the pins
    // with the manifests.
    let pins: [(&str, usize); 13] = [
        ("C-FROZEN", 291),
        ("C-SOURCE", 319),
        ("C-FHT", 93),
        ("C-POLICY", 64),
        ("gff3-header-report-parity", 2437),
        ("strip-parity", 577),
        ("seqcol-parity.json", SEQCOL_INPUTS),
        ("vitalstats-parity.json", VITALSTATS_INPUTS),
        ("combine-parity", 1057),
        ("convert-parity", 3021),
        ("c3-parentlink-golden", 44),
        ("genome-reference-parity reads", 57),
        ("fhgm-parity", FHGM_ENTRIES),
    ];
    assert_eq!(corpora, pins, "corpus input counts differ from the pins");

    let receipt = cases.receipt(&corpora);
    if let Some(mut out) = cases.out.take() {
        out.flush().unwrap();
    }
    println!("{}", serde_json::to_string_pretty(&receipt).unwrap());
    let dir = repo_root().join("target/receipts");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("wasm-native-cases.json"),
        serde_json::to_string_pretty(&receipt).unwrap() + "\n",
    )
    .unwrap();
    assert_eq!(
        receipt["cases"].as_u64().unwrap(),
        CASES,
        "the case count differs from the pin"
    );
}

/// The migrate cases (interface 0.12; specs/020 contracts/migrate.md M13.2,
/// M14.4): every C-FROZEN and C-SOURCE vector migrated whole with its
/// manifest's container, one in four also chunked (61-byte hash pieces,
/// 64 KiB write pieces) and one in eight as a check; then the parity set
/// of M14.4 and the binding's own cases (options, usage errors, gzip and
/// BGZF, metadata, a ledger, second passes that differ, splits, a large
/// body) and the ledger merge.
fn migrate_cases(cases: &mut Cases, roots: &[(&Pin, &Path)]) {
    let mut k = 0usize;
    for (pin, root) in roots {
        let manifest = corpus::manifest(root, pin);
        for vector in manifest["vectors"].as_array().unwrap() {
            let file = vector["file"].as_str().unwrap();
            let vid = vector["id"].as_str().unwrap();
            let input = Input::Path(root.join("conformance").join(file));
            let c = format_container(vector["format"].as_str().unwrap_or(""), file);
            let id = format!("migrate/{}/{vid}", pin.label);
            cases.migrate(&id, DEFAULT, c, &input, "");
            if k % 4 == 0 {
                cases.migrate_stream(
                    &format!("{id}/stream"),
                    DEFAULT,
                    c,
                    &input,
                    "",
                    VsPieces::Uniform(61),
                    VsPieces::Uniform(65536),
                    None,
                );
            }
            if k % 8 == 1 {
                cases.migrate(&format!("{id}/check"), DEFAULT, c, &input, CHECK);
            }
            k += 1;
        }
    }

    let source = roots
        .iter()
        .find(|(pin, _)| pin.label == "C-SOURCE")
        .map(|(_, root)| root.join("conformance"))
        .unwrap();
    let base = Input::Path(source.join("valid/fasta-lf.fhr.fasta"));
    let base_bytes = base.bytes();

    // M14.4's parity set: a migrated FASTA (with markers), needs-input, a
    // refused checksum, unchanged, a GFF3 with a ledger, a usage error.
    let (rc, doc, output) = cases.migrate("migrate/parity/migrated", DEFAULT, 1, &base, "");
    assert_eq!((rc, doc["status"].as_str()), (0, Some("migrated")), "{doc}");
    let markers = Input::Path(source.join("valid/fasta-raw-record-markers.fhr.fasta"));
    cases.migrate("migrate/parity/markers", DEFAULT, 1, &markers, "");
    let (_, needs, _) = cases.migrate(
        "migrate/parity/needs-input",
        DEFAULT,
        1,
        &base,
        r#"{"edits":[{"op":"remove","path":"/taxon/uri"}]}"#,
    );
    assert_eq!(needs["status"], "needs-input", "{needs}");
    let mut tampered = base_bytes.clone();
    let last = tampered.len() - 2;
    tampered[last] = if tampered[last] == b'A' { b'C' } else { b'A' };
    let tampered = Input::Bytes(tampered);
    let (_, refused, _) = cases.migrate("migrate/parity/refused", DEFAULT, 1, &tampered, "");
    assert_eq!(refused["status"], "refused", "{refused}");
    let migrated = Input::Bytes(output.clone());
    let (_, again, _) = cases.migrate("migrate/parity/unchanged", DEFAULT, 1, &migrated, "");
    assert_eq!(again["status"], "unchanged", "{again}");
    let gff3 = Input::Path(source.join("valid/fhgff3-crlf-canonical-parent.fhgff3.gff3"));
    let parent_new = format!("{}A=", "B".repeat(42));
    let ledger_doc = format!(
        r#"{{"ledger_version":"1.0","entries":[{{"file":"genome.fhr.fa","header_type":"FHR","old":"{}=","new":"{parent_new}"}}]}}"#,
        "A".repeat(43)
    );
    let with_ledger = json!({"ledger": [{"source": "ledger.json", "document": ledger_doc}], "label": "annotation.gff3"}).to_string();
    let (_, gff3_doc, _) = cases.migrate(
        "migrate/parity/gff3-ledger",
        DEFAULT,
        4,
        &gff3,
        &with_ledger,
    );
    assert_eq!(gff3_doc["status"], "migrated", "{gff3_doc}");
    let (rc, _, _) = cases.migrate(
        "migrate/parity/usage-error",
        DEFAULT,
        1,
        &base,
        r#"{"edits":[{"op":"remove","path":"/nope"}]}"#,
    );
    assert_eq!(rc, api::rc::INVALID_ARGUMENT);

    // Options, each kind of usage error, unknown containers.
    for (label, options) in [
        ("check", CHECK),
        ("label", r#"{"label":"genome.fhr.fa"}"#),
        (
            "operation",
            r#"{"operations":[{"op":"replace","path":"/genome","value":"Renamed"}]}"#,
        ),
        (
            "edit",
            r#"{"edits":[{"op":"set","path":"/genome","value":"Edited"}]}"#,
        ),
        (
            "test-failed",
            r#"{"operations":[{"op":"test","path":"/genome","value":"other"}]}"#,
        ),
        (
            "reserved-pointer",
            r#"{"operations":[{"op":"replace","path":"/schemaVersion","value":"9"}]}"#,
        ),
        (
            "unsupported-operation",
            r#"{"operations":[{"op":"move","from":"/genome","path":"/x"}]}"#,
        ),
        ("unknown-key", r#"{"nope":1}"#),
        ("not-json", "{"),
        ("not-an-object", "[]"),
        (
            "bad-ledger",
            r#"{"ledger":[{"source":"l.json","document":"{"}]}"#,
        ),
        ("check-label", r#"{"check_only":true,"label":"x"}"#),
    ] {
        cases.migrate(
            &format!("migrate/options/{label}"),
            DEFAULT,
            1,
            &base,
            options,
        );
    }
    // The cross-binding table (specs/021 PR-07): `tests/binding_table.rs`
    // checks what each case gives, here the module must give the same.
    let table = binding_table::data("cases.json");
    for case in table["migrate"].as_array().unwrap() {
        let engine = match &case["engine"] {
            Json::Null => DEFAULT,
            engine => cases.add_engine(engine.to_string()),
        };
        let input = &table["inputs"][case["input"].as_str().unwrap()];
        assert_eq!(input["container"], "fasta");
        let input = Input::Bytes(input["text"].as_str().unwrap().into());
        let id = format!("migrate/table/{}", case["name"].as_str().unwrap());
        let options = binding_table::options_text(case);
        let (rc, _, _) = cases.migrate(&id, engine, 1, &input, &options);
        assert_eq!(case["expect"]["rc"], rc, "{id}");
    }
    for c in [-1, 7, 42, -3] {
        cases.migrate(&format!("migrate/container/{c}"), DEFAULT, c, &base, "");
    }
    cases.migrate("migrate/container/auto", DEFAULT, 0, &base, "");
    cases.migrate("migrate/container/wrong", DEFAULT, 4, &base, "");
    cases.migrate("migrate/empty", DEFAULT, 1, &Input::Bytes(Vec::new()), "");
    cases.migrate("migrate/narrow", NARROW, 1, &base, "");

    // Compression: gzip and BGZF inputs give a plain output.
    let gz = Input::Bytes(gzip(&base_bytes));
    let bgz = Input::Bytes(bgzf(&base_bytes, 200));
    cases.migrate("migrate/gzip", DEFAULT, 1, &gz, "");
    cases.migrate("migrate/bgzf", DEFAULT, 1, &bgz, "");

    // Metadata (YAML and JSON): the output comes whole from finish.
    let yaml = Input::Bytes(
        api::convert_bytes(cases.engine(DEFAULT), 1, &base_bytes, 5)
            .unwrap()
            .1,
    );
    let json_meta = Input::Bytes(
        api::convert_bytes(cases.engine(DEFAULT), 1, &base_bytes, 6)
            .unwrap()
            .1,
    );
    let (_, meta, _) = cases.migrate("migrate/metadata-yaml", DEFAULT, 5, &yaml, "");
    assert_eq!(meta["status"], "migrated", "{meta}");
    cases.migrate("migrate/metadata-json", DEFAULT, 6, &json_meta, "");

    // A large body: pass 2 releases its output in pieces of about 1 MiB.
    let mut body = b">s\n".to_vec();
    for i in 0..60_000u32 {
        body.extend_from_slice(if i % 2 == 0 {
            b"ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGT\n"
        } else {
            b"TTGGCCAATTGGCCAATTGGCCAATTGGCCAATTGGCCAATTGGCCAATTGGCCAATTGG\n"
        });
    }
    let large = Input::Bytes(
        api::combine_bytes(cases.engine(DEFAULT), 1, &base_bytes, 1, &body)
            .unwrap()
            .1,
    );

    // Chunked: splits of each pass, statuses that have no pass 2, second
    // passes that differ from the first.
    let empty = Input::Bytes(Vec::new());
    let streams: Vec<(&str, i32, &Input, &str, VsPieces, VsPieces)> = vec![
        (
            "bytewise",
            1,
            &base,
            "",
            VsPieces::Uniform(1),
            VsPieces::Uniform(1),
        ),
        (
            "seven",
            1,
            &base,
            "",
            VsPieces::Uniform(7),
            VsPieces::Uniform(3),
        ),
        (
            "seeded",
            1,
            &base,
            "",
            VsPieces::Exact(seeded_cuts(0x12, base_bytes.len(), 9)),
            VsPieces::Exact(seeded_cuts(0x34, base_bytes.len(), 9)),
        ),
        (
            "check",
            1,
            &base,
            CHECK,
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "needs-input",
            1,
            &base,
            r#"{"edits":[{"op":"remove","path":"/taxon/uri"}]}"#,
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "refused",
            1,
            &tampered,
            "",
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "unchanged",
            1,
            &migrated,
            "",
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "usage-error",
            1,
            &base,
            r#"{"edits":[{"op":"remove","path":"/nope"}]}"#,
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "reserved-pointer",
            1,
            &base,
            r#"{"operations":[{"op":"replace","path":"/schemaVersion","value":"9"}]}"#,
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "bad-options",
            1,
            &base,
            "{",
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "container",
            42,
            &base,
            "",
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "gff3-ledger",
            4,
            &gff3,
            &with_ledger,
            VsPieces::Uniform(61),
            VsPieces::Uniform(65536),
        ),
        (
            "gzip",
            1,
            &gz,
            "",
            VsPieces::Uniform(13),
            VsPieces::Uniform(17),
        ),
        (
            "gzip-seeded",
            1,
            &gz,
            "",
            VsPieces::Exact(seeded_cuts(0x56, gz.bytes().len(), 7)),
            VsPieces::Exact(seeded_cuts(0x78, gz.bytes().len(), 7)),
        ),
        (
            "bgzf",
            1,
            &bgz,
            "",
            VsPieces::Uniform(64),
            VsPieces::Uniform(65536),
        ),
        (
            "metadata-yaml",
            5,
            &yaml,
            "",
            VsPieces::Uniform(7),
            VsPieces::Uniform(11),
        ),
        (
            "metadata-json",
            6,
            &json_meta,
            "",
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "empty",
            1,
            &empty,
            "",
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
        ),
        (
            "large",
            1,
            &large,
            "",
            VsPieces::Uniform(65536),
            VsPieces::Uniform(3 << 20),
        ),
        (
            "large-small-writes",
            1,
            &large,
            "",
            VsPieces::Uniform(1 << 20),
            VsPieces::Uniform(4096),
        ),
    ];
    for (label, c, input, options, hash, write) in streams {
        cases.migrate_stream(
            &format!("migrate-stream/{label}"),
            DEFAULT,
            c,
            input,
            options,
            hash,
            write,
            None,
        );
    }
    // A second pass that differs from the first: `refused` with
    // MIGRATE.input-changed (a header line, the payload, the compression,
    // a metadata document).
    let mut header_changed = base_bytes.clone();
    let at = header_changed
        .windows(6)
        .position(|w| w == b"genome")
        .unwrap();
    header_changed[at] = b'G';
    let mut payload_changed = base_bytes.clone();
    let last = payload_changed.len() - 2;
    payload_changed[last] = if payload_changed[last] == b'A' {
        b'C'
    } else {
        b'A'
    };
    let mut yaml_changed = yaml.bytes();
    yaml_changed.push(b'\n');
    for (label, c, input, second) in [
        ("header", 1, &base, Input::Bytes(header_changed)),
        ("payload", 1, &base, Input::Bytes(payload_changed)),
        ("compression", 1, &base, gz.clone()),
        (
            "shorter",
            1,
            &base,
            Input::Bytes(base_bytes[..base_bytes.len() - 1].to_vec()),
        ),
        ("metadata", 5, &yaml, Input::Bytes(yaml_changed)),
    ] {
        let (rc, json, _) = cases.migrate_stream(
            &format!("migrate-stream/changed/{label}"),
            DEFAULT,
            c,
            input,
            "",
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
            Some(&second),
        );
        assert_eq!(rc, 0, "{label}: {json}");
        assert!(json.contains("MIGRATE.input-changed"), "{label}: {json}");
    }

    // The ledger merge: an entry into an empty ledger, the same again, a
    // conflict, none, ledgers that do not read or cannot be written back,
    // entries that are not ledger entries.
    let entry = doc["ledger_entry"].to_string();
    let (rc, _, first) = cases.ledger_merge("ledger-merge/new", b"", entry.as_bytes());
    assert_eq!(rc, 0);
    cases.ledger_merge("ledger-merge/again", &first, entry.as_bytes());
    let mut conflict = doc["ledger_entry"].clone();
    conflict["new"] = json!(parent_new);
    let (rc, _, _) = cases.ledger_merge(
        "ledger-merge/conflict",
        &first,
        conflict.to_string().as_bytes(),
    );
    assert_eq!(rc, api::rc::INVALID_ARGUMENT);
    let mut identity = doc["ledger_entry"].clone();
    identity["new"] = identity["old"].clone();
    cases.ledger_merge(
        "ledger-merge/identity",
        &first,
        identity.to_string().as_bytes(),
    );
    cases.ledger_merge("ledger-merge/none", &first, b"");
    cases.ledger_merge("ledger-merge/null", &first, b"null");
    cases.ledger_merge("ledger-merge/white-space", b" \n\t", b" ");
    cases.ledger_merge("ledger-merge/gff3", ledger_doc.as_bytes(), entry.as_bytes());
    cases.ledger_merge("ledger-merge/not-json", b"{", entry.as_bytes());
    cases.ledger_merge(
        "ledger-merge/later-minor",
        br#"{"ledger_version":"1.7","entries":[]}"#,
        entry.as_bytes(),
    );
    cases.ledger_merge(
        "ledger-merge/major-2",
        br#"{"ledger_version":"2.0","entries":[]}"#,
        b"",
    );
    for (label, bad) in [
        ("array", "[1]".to_owned()),
        ("number", "1".to_owned()),
        ("not-json", "{".to_owned()),
        (
            "missing-old",
            r#"{"header_type":"FHR","new":"x"}"#.to_owned(),
        ),
        ("unknown-key", {
            let mut e = doc["ledger_entry"].clone();
            e["extra"] = json!(1);
            e.to_string()
        }),
        ("file-number", {
            let mut e = doc["ledger_entry"].clone();
            e["file"] = json!(7);
            e.to_string()
        }),
        ("non-canonical", {
            let mut e = doc["ledger_entry"].clone();
            e["old"] = json!(format!("{}=", "B".repeat(43)));
            e.to_string()
        }),
        ("file-absent", {
            let mut e = doc["ledger_entry"].clone();
            e.as_object_mut().unwrap().remove("file");
            e.to_string()
        }),
    ] {
        cases.ledger_merge(
            &format!("ledger-merge/entry/{label}"),
            &first,
            bad.as_bytes(),
        );
    }
}

/// The options document of a check (M2 `check_only`).
const CHECK: &str = r#"{"check_only":true}"#;

/// The parent-link cases (see the module docs); returns the corpora's input
/// counts.
fn parent_link_cases(cases: &mut Cases, spec: &Path) -> Vec<(&'static str, usize)> {
    let base = spec.join("conformance/fht-v0.7.0");
    let dev = spec.join("drafts/fht/upstream/conformance");
    let file = |rel: &str| -> Input {
        let path = match rel.split_once('/').unwrap() {
            ("published", rest) => base.join(rest),
            (_, rest) => dev.join(rest),
        };
        assert!(path.is_file(), "{} is missing", path.display());
        Input::Path(path)
    };
    let label = |s: &str| s.as_bytes().to_vec();

    // Every golden configuration: the C3 vectors with every parent and each
    // withheld, both strictness modes, AUTO and FASTA. The native document
    // must say what the golden summary (pinned against the C ABI and PyO3)
    // says.
    let golden = load("c3-parentlink-golden.json");
    let entries = golden["cases"].as_array().unwrap();
    assert_eq!(entries.len() as u64, golden["count"].as_u64().unwrap());
    let mut gzip_targets = BTreeSet::new();
    for (i, entry) in entries.iter().enumerate() {
        let c = if entry["container"] == "fasta" { 1 } else { 0 };
        let flags = u32::from(entry["require_all"].as_bool().unwrap());
        let target = file(entry["target"].as_str().unwrap());
        let parents: Vec<(Vec<u8>, i32, Input)> = entry["parents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    label(p["label"].as_str().unwrap()),
                    c,
                    file(p["file"].as_str().unwrap()),
                )
            })
            .collect();
        let id = format!("parent-links/golden/{i}");
        let doc = cases.parent_links(&id, DEFAULT, c, &target, &parents, flags);
        assert_eq!(
            golden_summary(&doc),
            entry["expected"],
            "{id}: the document differs from the golden summary"
        );
        // The parents (and once per target the target) as gzip and BGZF:
        // the same verdicts, read through the decoders.
        for (kind, pack) in [
            ("gzip", gzip as fn(&[u8]) -> Vec<u8>),
            ("bgzf", |b: &[u8]| bgzf(b, 4096)),
        ] {
            let packed: Vec<(Vec<u8>, i32, Input)> = parents
                .iter()
                .map(|(l, c, d)| (l.clone(), *c, Input::Bytes(pack(&d.bytes()))))
                .collect();
            let doc = cases.parent_links(
                &format!("{id}/{kind}-parents"),
                DEFAULT,
                c,
                &target,
                &packed,
                flags,
            );
            assert_eq!(doc["status"], entry["expected"]["status"], "{id} {kind}");
            if gzip_targets.insert((entry["target"].as_str().unwrap().to_owned(), kind)) {
                let t = Input::Bytes(pack(&target.bytes()));
                cases.parent_links(
                    &format!("{id}/{kind}-target"),
                    DEFAULT,
                    c,
                    &t,
                    &packed,
                    flags,
                );
            }
        }
        // Narrow header limits: the reports and views carry limit results.
        if i % 4 == 0 {
            cases.parent_links(&format!("{id}/narrow"), NARROW, c, &target, &parents, flags);
        }
    }

    // Every pooled read of the genomeReference manifest as a parent of the
    // matching genome, with the container its name gives (metadata YAML for
    // a name the reference does not read) and with `auto`; then all at once.
    let manifest = load("genome-reference-parity.json");
    let decode = |name: &str| {
        BASE64
            .decode(manifest["genomes"][name].as_str().unwrap().as_bytes())
            .unwrap()
    };
    let genome = Input::Bytes(decode("match.fhr.fa"));
    let reads = manifest["reads"].as_object().unwrap();
    let mut all = Vec::new();
    for name in reads.keys() {
        let c = match api::container_for_name(name) {
            api::C_UNSUPPORTED => 5,
            c => c,
        };
        let data = Input::Bytes(decode(name));
        for (suffix, container) in [("named", c), ("auto", 0)] {
            cases.parent_links(
                &format!("parent-links/reads/{name}/{suffix}"),
                DEFAULT,
                0,
                &genome,
                &[(label(name), container, data.clone())],
                0,
            );
        }
        all.push((label(name), c, data));
    }
    for flags in [0, 1] {
        cases.parent_links(
            &format!("parent-links/reads/all/f{flags}"),
            DEFAULT,
            0,
            &genome,
            &all,
            flags,
        );
    }

    // The C ABI suite's reference views: a genome the reference reads,
    // headers it refuses, ones it raises on, and a metadata container.
    let g = b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n;~schemaVersion: '2.1'\n\
              ;~genome: g\n;~seqcol_id: SSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSS\n\
              ;~checksum: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n>chr1\nACGT\n"
        .to_vec();
    let with = |line: &[u8]| Input::Bytes([b";~".as_slice(), line, b"\n", &g].concat());
    let big = format!("x-junk: {}", "9".repeat(4301));
    let twice = format!("x-junk: [{}, {}]", "9".repeat(4301), "9".repeat(4302));
    let views: Vec<(Vec<u8>, i32, Input)> = vec![
        (label("read.fa"), 1, Input::Bytes(g.clone())),
        (label("inf.fa"), 1, with(b"x-junk: .inf")),
        (label("big.fa"), 1, with(big.as_bytes())),
        (label("twice.fa"), 1, with(twice.as_bytes())),
        (label("key.fa"), 1, with(b"x-junk: {1: x}")),
        (label("ls.fa"), 1, with("x-junk: a\u{2028}b".as_bytes())),
        (label("utf8.fa"), 1, with(b"x-junk: \xff")),
        (label("yaml.fa"), 1, with(b"a: b: c")),
        (
            label("gzip.fa.gz"),
            1,
            Input::Bytes(b"\x1f\x8b\x08\x00garbage".to_vec()),
        ),
        (label("meta.yaml"), 5, Input::Bytes(g.clone())),
    ];
    let doc = cases.parent_links(
        "parent-links/views",
        DEFAULT,
        0,
        &Input::Bytes(g.clone()),
        &views,
        0,
    );
    let statuses: Vec<&str> = doc["parents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["reference"]["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        [
            "read", "unread", "unread", "unread", "unread", "unread", "unread", "raised", "raised",
            "unread"
        ],
        "the C ABI suite's reference views"
    );
    assert_eq!(
        doc["parents"][3]["reference"]["exact"], false,
        "order-dependent reason"
    );

    // Labels: control and format characters, non-ASCII, a long one (cut in
    // messages), duplicates; and a parent given twice.
    let mismatched = file("published/invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
    let parent = file("dev/parents/parent-genome.fhr.fasta");
    let labels: Vec<(Vec<u8>, i32, Input)> = [
        "a\nb\tc\u{1b}[31m\u{202e}gnp.exe".to_owned(),
        "génome-α.fa".to_owned(),
        "x".repeat(300),
        "dup".to_owned(),
        "dup".to_owned(),
        String::new(),
    ]
    .into_iter()
    .map(|l| (l.into_bytes(), 0, parent.clone()))
    .collect();
    cases.parent_links("parent-links/labels", DEFAULT, 0, &mismatched, &labels, 0);
    let unescaped: Vec<(Vec<u8>, i32, Input)> = ["a\nb", "\u{2028}", "\u{e0041}", "\\"]
        .iter()
        .map(|l| (label(l), 0, parent.clone()))
        .collect();
    cases.parent_links(
        "parent-links/labels/controls",
        DEFAULT,
        0,
        &mismatched,
        &unescaped,
        1,
    );

    // Empty and missing inputs; no parents; a target without a header.
    let empty = Input::Bytes(Vec::new());
    cases.parent_links("parent-links/empty/target", DEFAULT, 0, &empty, &[], 0);
    cases.parent_links(
        "parent-links/empty/target/require-all",
        DEFAULT,
        1,
        &empty,
        &[],
        1,
    );
    cases.parent_links("parent-links/no-parents", DEFAULT, 0, &mismatched, &[], 0);
    cases.parent_links(
        "parent-links/no-parents/require-all",
        DEFAULT,
        0,
        &mismatched,
        &[],
        1,
    );
    cases.parent_links(
        "parent-links/empty/parent",
        DEFAULT,
        0,
        &mismatched,
        &[
            (label("empty"), 0, empty.clone()),
            (label("empty.fa"), 1, empty.clone()),
        ],
        0,
    );
    cases.parent_links(
        "parent-links/plain-target",
        DEFAULT,
        1,
        &Input::Bytes(b">s\nACGT\n".to_vec()),
        &[(label("p"), 1, parent.clone())],
        1,
    );
    // Every container for a parent and the target.
    for c in 0..=6 {
        cases.parent_links(
            &format!("parent-links/containers/{c}"),
            DEFAULT,
            c,
            &mismatched,
            &[(label("p"), c, parent.clone())],
            0,
        );
    }

    // Limits: over the narrow engine's two parents and 8-byte labels (the
    // count first, then the first label over), exactly at them, and past
    // the default 4,096 parents with the limit raised.
    let two = vec![
        (label("p0"), 0, parent.clone()),
        (label("12345678"), 0, parent.clone()),
    ];
    cases.parent_links("parent-links/limits/at", PL_NARROW, 0, &mismatched, &two, 0);
    let mut three = two.clone();
    three.push((label("p2"), 0, parent.clone()));
    cases.parent_links(
        "parent-links/limits/parents",
        PL_NARROW,
        0,
        &mismatched,
        &three,
        0,
    );
    let long = vec![
        (label("p0"), 0, parent.clone()),
        (label("123456789"), 0, parent.clone()),
    ];
    cases.parent_links(
        "parent-links/limits/label",
        PL_NARROW,
        0,
        &mismatched,
        &long,
        0,
    );
    let tiny = Input::Bytes(b">s\nA\n".to_vec());
    let many: Vec<(Vec<u8>, i32, Input)> = (0..4097)
        .map(|i| (format!("p{i}").into_bytes(), 1, tiny.clone()))
        .collect();
    cases.parent_links(
        "parent-links/limits/default-4096",
        DEFAULT,
        0,
        &mismatched,
        &many,
        0,
    );
    cases.parent_links(
        "parent-links/limits/raised",
        PL_RAISED,
        0,
        &mismatched,
        &many,
        0,
    );
    let long_label = vec![(vec![b'x'; 4097], 0, parent.clone())];
    cases.parent_links(
        "parent-links/limits/default-label",
        DEFAULT,
        0,
        &mismatched,
        &long_label,
        0,
    );

    // Argument failures: the target container, unknown flags, a parent's
    // container or label (not UTF-8), each before the limits.
    let one = [(label("p"), 0, parent.clone())];
    for (i, (target_c, parent_c, flags)) in [
        (7, 0, 0),
        (-1, 0, 0),
        (0, 7, 0),
        (0, -2, 0),
        (0, 0, 2),
        (0, 0, 0x8000_0001),
    ]
    .into_iter()
    .enumerate()
    {
        let parents = vec![(label("p"), parent_c, parent.clone())];
        cases.parent_links(
            &format!("bad-args/parent-links/{i}"),
            DEFAULT,
            target_c,
            &mismatched,
            &parents,
            flags,
        );
    }
    cases.parent_links(
        "bad-args/parent-links/label-not-utf8",
        DEFAULT,
        0,
        &mismatched,
        &[
            (label("ok"), 0, parent.clone()),
            (b"\xff".to_vec(), 0, parent.clone()),
        ],
        0,
    );
    cases.parent_links(
        "bad-args/parent-links/before-limits",
        PL_NARROW,
        0,
        &mismatched,
        &[
            one[0].clone(),
            one[0].clone(),
            (b"\xff".to_vec(), 0, parent.clone()),
        ],
        0,
    );
    vec![
        ("c3-parentlink-golden", entries.len()),
        ("genome-reference-parity reads", reads.len()),
    ]
}

/// `fhgm-parity.json`'s entries, those whose contract selection is one the
/// call takes (native or draft; an unknown selection never reaches the
/// engine call, as in the C ABI suite), and those whose document equals the
/// reference's recorded result in every field the manifest records
/// (`tests/fhgm_parity.rs` pins the rest: PyYAML messages that are the
/// engine reader's own and the named divergences).
const FHGM_ENTRIES: usize = 1921;
const FHGM_SELECTABLE: usize = 1916;
/// `tests/fhgm_parity.rs`'s 1,715 exact entries less the five unknown
/// selections (all exact lane refusals there).
const FHGM_EXACT: usize = 1710;

/// The PyO3 `fhgm_check_models` dict of a native result, as JSON (an
/// independent projection of the engine's result, for the document's
/// native check).
fn fhgm_projection(
    result: &Result<fair_bioheaders_tools::FhgmReport, fair_bioheaders_tools::FhgmError>,
) -> Json {
    use fair_bioheaders_tools::FhgmError;
    let rules =
        |rules: &std::collections::BTreeMap<String, fair_bioheaders_tools::fhgm::RuleEvidence>| {
            Json::Object(
                rules
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            json!({"status": v.status.as_str(), "reason": v.reason}),
                        )
                    })
                    .collect(),
            )
        };
    let mut out = json!({
        "status": "report", "report": null, "inexact": [], "divergences": [],
        "message": null, "raised": null, "diagnostic": null,
    });
    match result {
        Ok(r) => {
            out["report"] = json!({
                "label": r.label,
                "contract": r.contract,
                "model": r.model.as_str(),
                "header": r.header.as_str(),
                "checksum": r.checksum.as_str(),
                "feature": r.feature.as_str(),
                "feature_reason": r.feature_reason,
                "rule": r.rule,
                "reason": r.reason,
                "base": r.base,
                "base_sha256": r.base_sha256,
                "records": r.records,
                "pointers": r.pointers.iter().map(|p| json!({"modelId": p.model_id, "verdict": p.verdict, "detail": p.detail})).collect::<Vec<_>>(),
                "history": r.history,
                "disclosure": r.disclosure,
                "rules": rules(&r.rules),
                "snapshots": r.snapshots.iter().map(|s| json!({"subject": s.subject, "rules": rules(&s.rules)})).collect::<Vec<_>>(),
                "warnings": r.warnings,
                "lines": r.lines(),
            });
            out["inexact"] = json!(r.inexact);
            out["divergences"] = json!(r.divergences);
        }
        Err(FhgmError::Lane(message)) => {
            out["status"] = json!("lane");
            out["message"] = json!(message);
        }
        Err(FhgmError::Raised {
            python_type,
            message,
            message_exact,
            divergences,
        }) => {
            out["status"] = json!("raised");
            out["raised"] =
                json!({"type": python_type, "message": message, "exact": message_exact});
            out["divergences"] = json!(divergences);
        }
        Err(FhgmError::Limit(d)) => {
            out["status"] = json!("limit");
            out["diagnostic"] = api::diagnostic(d);
        }
        Err(FhgmError::Engine(e)) => panic!("an engine failure has a document: {e}"),
    }
    out
}

/// A blob of `fhgm-parity.json` (gzip, base64), its digest checked.
fn fhgm_blob(manifest: &Json, digest: &str) -> Vec<u8> {
    use std::io::Read;
    let packed = BASE64
        .decode(manifest["blobs"][digest].as_str().expect("blob").as_bytes())
        .unwrap();
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&packed[..])
        .read_to_end(&mut out)
        .unwrap();
    assert_eq!(corpus::sha256_hex(&out), digest, "blob digest");
    out
}

/// The reference's layers of an entry, expanded as `tests/fhgm_parity.rs`
/// expands them.
fn fhgm_expected(manifest: &Json, entry: &Json) -> Json {
    let selection = &manifest["selections"][entry["selection"].as_str().unwrap()];
    let mut layers = entry["layers"].clone();
    for key in ["contract", "disclosure", "feature_reason"] {
        layers[key] = selection[key].clone();
    }
    let expand = |rules: &Json| {
        let standard = |rule: &str| match rule {
            "K1" => "transport evaluated",
            "K2" => "all record shapes evaluated",
            "K3" => "all model identities evaluated",
            "K4" => "complete inventory evaluated",
            "K5" => "all references compared",
            _ => "selected-file revision claims evaluated",
        };
        let mut out = serde_json::Map::new();
        for n in 1..=6 {
            let rule = format!("K{n}");
            let value = match rules.get(&rule) {
                None => json!({"status": "not-run", "reason": "prerequisite not met"}),
                Some(Json::String(s)) if s == "pass" => {
                    json!({"status": "pass", "reason": standard(&rule)})
                }
                Some(other) => other.clone(),
            };
            out.insert(rule, value);
        }
        Json::Object(out)
    };
    layers["rules"] = expand(&layers["rules"]);
    if let Some(snapshots) = layers["snapshots"].as_array_mut() {
        for snapshot in snapshots {
            snapshot["rules"] = expand(&snapshot["rules"]);
        }
    }
    layers
}

/// Whether a document equals the reference's recorded result.
fn fhgm_matches_reference(manifest: &Json, entry: &Json, doc: &Json) -> bool {
    if let Some(raises) = entry.get("raises") {
        let (kind, message, exact) = match doc["status"].as_str() {
            Some("lane") => ("FHGMLaneError", &doc["message"], true),
            Some("raised") => (
                doc["raised"]["type"].as_str().unwrap(),
                &doc["raised"]["message"],
                doc["raised"]["exact"] == json!(true),
            ),
            _ => return false,
        };
        return exact && kind == raises["type"] && *message == raises["message"];
    }
    if doc["status"] != "report" {
        return false;
    }
    let report = &doc["report"];
    let expected = fhgm_expected(manifest, entry);
    let selection = &manifest["selections"][entry["selection"].as_str().unwrap()];
    let warnings = match entry.get("warnings") {
        None => json!([]),
        Some(_) => Json::Array(
            selection["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|w| w["message"].clone())
                .collect(),
        ),
    };
    let same_layers = expected
        .as_object()
        .unwrap()
        .iter()
        .all(|(k, v)| report[k.as_str()] == *v);
    let text = report["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    same_layers
        && report["warnings"] == warnings
        && report["label"] == selection["label"]
        && entry
            .get("text")
            .is_none_or(|t| t.as_str() == Some(text.as_str()))
}

/// The FHGM cases (see the module docs); returns the corpus's entry count.
fn fhgm_cases(cases: &mut Cases) -> Vec<(&'static str, usize)> {
    use fair_bioheaders_tools::FhgmContract;
    use fair_bioheaders_tools::fhgm::gate_value_enabled;
    let manifest = load("fhgm-parity.json");
    let entries = manifest["entries"].as_array().unwrap();
    let mut selectable = 0;
    let mut exact = 0;
    let mut passing: Vec<(Vec<u8>, Vec<Vec<u8>>, i32)> = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let id = entry["id"].as_str().unwrap();
        let Ok(contract) = FhgmContract::from_selection(entry["contract"].as_str()) else {
            continue;
        };
        selectable += 1;
        let contract = match contract {
            FhgmContract::Native => api::FHGM_NATIVE,
            FhgmContract::Draft => api::FHGM_DRAFT,
        };
        let flags = u32::from(gate_value_enabled(entry["enabled"].as_str()));
        let data = fhgm_blob(&manifest, entry["input"].as_str().unwrap());
        let prior: Vec<Vec<u8>> = entry["predecessors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| fhgm_blob(&manifest, d.as_str().unwrap()))
            .collect();
        let inputs: Vec<Input> = prior.iter().cloned().map(Input::Bytes).collect();
        let doc = cases.fhgm(
            &format!("fhgm/{id}"),
            DEFAULT,
            &Input::Bytes(data.clone()),
            &inputs,
            contract,
            flags,
        );
        if fhgm_matches_reference(&manifest, entry, &doc) {
            exact += 1;
        }
        if doc["report"]["model"] == "pass" && passing.len() < 64 {
            passing.push((data.clone(), prior.clone(), contract));
        }
        // A quarter again under narrow limits (limit results), and every
        // tenth with the lane closed.
        if i % 4 == 0 {
            cases.fhgm(
                &format!("fhgm/narrow/{id}"),
                NARROW,
                &Input::Bytes(data.clone()),
                &inputs,
                contract,
                flags,
            );
        }
        if i % 10 == 0 && flags != 0 {
            cases.fhgm(
                &format!("fhgm/closed/{id}"),
                DEFAULT,
                &Input::Bytes(data.clone()),
                &inputs,
                contract,
                0,
            );
        }
    }
    assert_eq!(selectable, FHGM_SELECTABLE, "selectable FHGM entries");
    eprintln!("fhgm: {exact} of {selectable} documents equal the reference's result");
    assert_eq!(exact, FHGM_EXACT, "FHGM documents equal to the reference");
    assert!(passing.len() >= 16, "passing FHGM carriers");

    // --- byte-level variants of passing carriers.
    let (carrier, prior, contract) = passing[0].clone();
    let prior_inputs: Vec<Input> = prior.iter().cloned().map(Input::Bytes).collect();
    let crlf: Vec<u8> = String::from_utf8(carrier.clone())
        .unwrap()
        .replace('\n', "\r\n")
        .into_bytes();
    let variants: Vec<(&str, Vec<u8>)> = vec![
        ("empty", Vec::new()),
        ("gzip", gzip(&carrier)),
        ("crlf", crlf),
        ("truncated", carrier[..carrier.len() / 2].to_vec()),
        (
            "no-final-newline",
            carrier.strip_suffix(b"\n").unwrap_or(&carrier).to_vec(),
        ),
        ("nul", [carrier.clone(), b"\0\n".to_vec()].concat()),
        ("not-utf8", [carrier.clone(), b"\xff\n".to_vec()].concat()),
        ("bom", [b"\xef\xbb\xbf".to_vec(), carrier.clone()].concat()),
    ];
    for (name, bytes) in variants {
        for flags in [0, 1] {
            cases.fhgm(
                &format!("fhgm/variant/{name}/{flags}"),
                DEFAULT,
                &Input::Bytes(bytes.clone()),
                &prior_inputs,
                contract,
                flags,
            );
        }
    }
    // Predecessors: none, empty, gzip, repeated, the carrier itself, many.
    let p = |b: &[u8]| Input::Bytes(b.to_vec());
    let one = prior
        .first()
        .cloned()
        .unwrap_or_else(|| passing[1].0.clone());
    let sets: Vec<(&str, Vec<Input>)> = vec![
        ("none", vec![]),
        ("empty", vec![p(b"")]),
        ("gzip", vec![p(&gzip(&one))]),
        ("repeated", vec![p(&one), p(&one), p(&one)]),
        ("itself", vec![p(&carrier)]),
        (
            "every-passing",
            passing.iter().map(|(c, _, _)| p(c)).collect(),
        ),
        (
            "many",
            (0..300).map(|i| p(&passing[i % passing.len()].0)).collect(),
        ),
    ];
    for (name, set) in sets {
        for c in [api::FHGM_NATIVE, api::FHGM_DRAFT] {
            cases.fhgm(
                &format!("fhgm/predecessors/{name}/{c}"),
                DEFAULT,
                &Input::Bytes(carrier.clone()),
                &set,
                c,
                1,
            );
        }
    }
    // Synthetic carriers (see `fhgm_carrier`).
    let engine = api::engine_new(b"").unwrap();
    for (name, models, rows) in [
        ("models-1-rows-0", 1, 0),
        ("models-50-rows-0", 50, 0),
        ("models-5-rows-20000", 5, 20_000),
        ("models-400-rows-400", 400, 400),
    ] {
        let first = fhgm_carrier(&engine, models, rows, None);
        let second = fhgm_carrier(&engine, models, rows, Some(&first));
        cases.fhgm(
            &format!("fhgm/synthetic/{name}"),
            DEFAULT,
            &p(&first),
            &[],
            api::FHGM_NATIVE,
            1,
        );
        let doc = cases.fhgm(
            &format!("fhgm/synthetic/{name}/revision"),
            DEFAULT,
            &p(&second),
            &[p(&first)],
            api::FHGM_NATIVE,
            1,
        );
        assert_eq!(doc["report"]["model"], "pass", "{name}: {doc}");
        assert_eq!(
            doc["report"]["pointers"].as_array().unwrap().len(),
            models,
            "{name}"
        );
        // Without its predecessor every pointer is unresolvable (K6).
        let doc = cases.fhgm(
            &format!("fhgm/synthetic/{name}/unresolved"),
            DEFAULT,
            &p(&second),
            &[],
            api::FHGM_DRAFT,
            1,
        );
        assert_eq!(doc["report"]["rule"], "K6", "{name}: {doc}");
    }
    // Argument failures, each before anything else.
    for (name, contract, flags) in [
        ("flags-2", api::FHGM_NATIVE, 2),
        ("flags-high", api::FHGM_NATIVE, 0x8000_0000),
        ("flags-and-contract", 7, 3),
        ("contract-2", 2, 1),
        ("contract-negative", -1, 1),
        ("contract-max", i32::MAX, 0),
    ] {
        let doc = cases.fhgm(
            &format!("fhgm/arguments/{name}"),
            DEFAULT,
            &p(&carrier),
            &[p(b"")],
            contract,
            flags,
        );
        assert_eq!(doc["code"], api::rc::INVALID_ARGUMENT, "{name}");
    }
    vec![("fhgm-parity", entries.len())]
}

/// A synthetic FHGM carrier that passes K1-K6: `models` records, each
/// targeting its own root gene row, and `rows` more feature rows; with
/// `previous`, the next version of `previous`, every record a revision of
/// its record there. Its checksum is the one the engine computes.
fn fhgm_carrier(engine: &Engine, models: usize, rows: usize, previous: Option<&[u8]>) -> Vec<u8> {
    let genome =
        r#"{"accession":"SYNTHETIC_ASSEMBLY.1","seqcol_id":"J3Hvvqu0USaOuxA-3wRFyZ3YPdnSEDCp"}"#;
    let previous_checksum = previous.map(|p| {
        let text = String::from_utf8_lossy(p);
        text.lines()
            .find_map(|l| l.strip_prefix("#~checksum: "))
            .unwrap()
            .to_owned()
    });
    let version = if previous.is_some() { 2 } else { 1 };
    let records: Vec<String> = (0..models)
        .map(|i| {
            let predecessor = previous_checksum.as_ref().map_or(String::new(), |c| {
                format!(r#","predecessor":{{"annotationChecksum":"{c}","modelId":"m{i}","modelVersion":"1"}}"#)
            });
            format!(
                r#"{{"featureId":"g{i}","modelId":"m{i}","modelVersion":"{version}"{predecessor},"reference":{{"genomeReference":{genome}}}}}"#
            )
        })
        .collect();
    let mut text = format!(
        "##gff-version 3\n#~schema: \"https://w3id.org/fair-bioheaders/fhgff3/v0.5.0\"\n#~schemaVersion: \"1.1\"\n#~annotation: \"Synthetic\"\n#~taxon: {{\"name\":\"Synthetic example\"}}\n#~metadataAuthor: [{{\"name\":\"Example curator\"}}]\n#~dateCreated: \"2026-11-10\"\n#~genomeReference: {genome}\n#~version: \"{version}\"\n#~x-fhgm-models: [{}]\n#~checksum: CHECKSUM\n",
        records.join(",")
    );
    for i in 0..models {
        text.push_str(&format!(
            "chr1\tsynthetic\tgene\t{}\t{}\t.\t+\t.\tID=g{i}\n",
            10 * i + 1,
            10 * i + 9
        ));
    }
    for i in 0..rows {
        text.push_str(&format!(
            "chr1\tsynthetic\tmRNA\t{}\t{}\t.\t+\t.\tID=r{i};Parent=g{}\n",
            i + 1,
            i + 5,
            i % models.max(1)
        ));
    }
    let report: Json =
        serde_json::from_str(&api::verify_bytes(engine, 1, 4, text.as_bytes()).unwrap()).unwrap();
    let computed = report["checksum"]["computed"].as_str().unwrap();
    text.replace("CHECKSUM", computed).into_bytes()
}

/// The golden summary (`parentlink_abi.rs` `rust_summary`) of a Wasm
/// parent-link document.
fn golden_summary(doc: &Json) -> Json {
    let report = |r: &Json| {
        json!({
            "outcome": r["outcome"],
            "header_type": r["selection"]["header_type"],
            "computed": r["checksum"]["computed"],
            "diagnostics": r["diagnostics"].as_array().unwrap().iter().map(|d| json!({
                "severity": d["severity"],
                "code": d["code"],
                "rule": d["rule"],
                "layer": d["layer"],
                "message": d["message"],
                "line": d["header_line"],
                "offset": d["byte_offset"],
                "len": d["byte_len"],
                "pointer": d["json_pointer"],
            })).collect::<Vec<_>>(),
        })
    };
    json!({
        "status": doc["status"],
        "claims": doc["claims"],
        "parents": doc["parents"].as_array().unwrap().iter().map(|p| json!({
            "label": p["label"],
            "disposition": p["disposition"],
            "code": p["code"],
            "message": p["message"],
            "report": report(&p["report"]),
        })).collect::<Vec<_>>(),
        "target": report(&doc["target"]),
        "diagnostics": doc["diagnostics"].as_array().unwrap().iter().map(|d| json!({
            "severity": d["severity"],
            "code": d["code"],
            "rule": d["rule"],
            "message": d["message"],
            "pointer": d["json_pointer"],
            "parent": d["parent"],
        })).collect::<Vec<_>>(),
        "notices": doc["notices"],
    })
}

/// The chunked vitalStats's own cases (interface 0.8): inputs across the
/// 1 MiB windows (gzip, so the cases stay small), splits at gzip member
/// and BGZF block boundaries, between CR and LF and inside header lines,
/// feeding on after the verdict, and a truncated gzip.
fn vital_stats_stream_cases(cases: &mut Cases) {
    const WINDOW: usize = 1 << 20;
    // A bad base and a late header line on either side of a window
    // boundary (the late line wins only in the bad base's window or an
    // earlier one), LF and CRLF; many tiny records; one long line.
    let window_input = |bad_at: usize, late_at: usize, eol: &[u8]| {
        let mut out = b";~schema: x".to_vec();
        out.extend_from_slice(eol);
        out.extend_from_slice(b">r");
        out.extend_from_slice(eol);
        let (mut bad, mut late) = (Some(bad_at), Some(late_at));
        while out.len() < 3 * WINDOW + 5000 {
            if bad.is_some_and(|b| out.len() >= b) {
                out.extend_from_slice(b"ACGX");
                out.extend_from_slice(eol);
                bad = None;
            }
            if late.is_some_and(|l| out.len() >= l) {
                out.extend_from_slice(b";~late: 1");
                out.extend_from_slice(eol);
                late = None;
            }
            out.extend_from_slice(&b"ACGTNNacgt".repeat(8));
            out.extend_from_slice(eol);
        }
        out
    };
    let mut inputs: Vec<(String, Vec<u8>)> = Vec::new();
    for (bad, late) in [
        (1000, WINDOW + 5000),
        (WINDOW + 100, 2000),
        (WINDOW - 90, WINDOW - 40),
        (usize::MAX, usize::MAX),
    ] {
        for (tag, eol) in [("lf", &b"\n"[..]), ("crlf", b"\r\n")] {
            let name = format!("window/bad{bad}/late{late}/{tag}")
                .replace(&usize::MAX.to_string(), "none");
            inputs.push((name, window_input(bad, late, eol)));
        }
    }
    let mut tiny = Vec::new();
    for i in 0..100_000 {
        tiny.extend_from_slice(if i % 1000 == 7 { b">e\n" } else { b">s\nAN\n" });
    }
    inputs.push(("tiny-records".into(), tiny));
    let mut long = b">one\n".to_vec();
    long.extend(std::iter::repeat_n(b'G', 2 * WINDOW + 17));
    inputs.push(("one-long-line".into(), long));
    for (i, (name, plain)) in inputs.iter().enumerate() {
        let gz = Input::Bytes(gzip(plain));
        let len = gz.bytes().len();
        cases.vital_stats(&format!("vital-stats/{name}/gzip"), &gz);
        for (tag, pieces) in [
            ("c65536", VsPieces::Uniform(65_536)),
            (
                "seeded",
                VsPieces::Exact(seeded_cuts(100 + i as u64, len, 12)),
            ),
        ] {
            cases.vital_stats_stream(
                &format!("vital-stats-stream/{name}/gzip/{tag}"),
                DEFAULT,
                pieces,
                false,
                &gz,
            );
        }
        // BGZF, cut at every block boundary and one byte either side.
        let mut blocks = Vec::new();
        let b = bgzf(plain, 65_280);
        let mut at = 0;
        while at < b.len() {
            blocks.extend([at.saturating_sub(1), at, at + 1]);
            let size = u16::from_le_bytes([b[at + 16], b[at + 17]]) as usize + 1;
            at += size;
        }
        cases.vital_stats_stream(
            &format!("vital-stats-stream/{name}/bgzf/blocks"),
            DEFAULT,
            VsPieces::Exact(sizes_at(b.len(), &blocks)),
            false,
            &Input::Bytes(b),
        );
    }
    // Small inputs: CRLF split between CR and LF, header lines split
    // inside, gzip members cut at their boundaries.
    let small: [&[u8]; 4] = [
        b";~a: b\r\n;~c: d\r\n>s1 x\r\nACGT\r\nNNNN\r\nacgt\r\n>e\r\n>s2\r\nGGCC\r\n",
        b";~a: b\r;~c: d\r>s1\rACGTN\rAC\r",
        b">s\nACGT\n;~late: x\n>t\nA\n",
        b">s\nACGT\n>t\nAXGT\n;~late: x\n",
    ];
    for (i, data) in small.iter().enumerate() {
        let mut cuts = Vec::new();
        for (k, w) in data.windows(2).enumerate() {
            if w == b"\r\n" || w[0] == b';' || w[1] == b'~' {
                cuts.push(k + 1);
            }
        }
        cases.vital_stats_stream(
            &format!("vital-stats-stream/small/{i}/eol-cuts"),
            DEFAULT,
            VsPieces::Exact(sizes_at(data.len(), &cuts)),
            false,
            &Input::Bytes(data.to_vec()),
        );
        let mut members = Vec::new();
        let mut cuts = Vec::new();
        for piece in data.chunks(5) {
            cuts.extend([members.len(), members.len() + 1]);
            members.extend(gzip(piece));
        }
        cases.vital_stats_stream(
            &format!("vital-stats-stream/small/{i}/gzip-members"),
            DEFAULT,
            VsPieces::Exact(sizes_at(members.len(), &cuts)),
            false,
            &Input::Bytes(members),
        );
        for chunk in [1, 3] {
            cases.vital_stats_stream(
                &format!("vital-stats-stream/small/{i}/after-complete/c{chunk}"),
                DEFAULT,
                VsPieces::Uniform(chunk),
                true,
                &Input::Bytes(data.to_vec()),
            );
        }
    }
    // A truncated gzip member (found at the finish), byte by byte.
    let gz = gzip(b">s\nACGT\n");
    cases.vital_stats_stream(
        "vital-stats-stream/truncated-gzip/c1",
        DEFAULT,
        VsPieces::Uniform(1),
        false,
        &Input::Bytes(gz[..gz.len() - 3].to_vec()),
    );
}

/// The chunked combine of one `combine-parity.json` entry (interface 0.9):
/// pass 1 in 61-byte pieces and pass 2 in 64 KiB ones (the other way round
/// for odd entries); a quarter also as gzip at seeded cuts (pass 2 cut
/// elsewhere) and as BGZF cut at its block boundaries; an eighth under
/// narrow limits.
fn combine_stream_entry(
    cases: &mut Cases,
    i: usize,
    meta_c: i32,
    metadata: &Input,
    seq_c: i32,
    sequence: &Input,
) {
    let (hash, write) = if i % 2 == 0 {
        (61, 65_536)
    } else {
        (65_536, 61)
    };
    cases.combine_stream(
        &format!("combine-stream/{i}"),
        DEFAULT,
        meta_c,
        metadata,
        seq_c,
        sequence,
        VsPieces::Uniform(hash),
        VsPieces::Uniform(write),
        None,
    );
    let plain = sequence.bytes();
    if i % 4 == 0 && !plain.starts_with(&[0x1f, 0x8b]) {
        let gz = gzip(&plain);
        let len = gz.len();
        cases.combine_stream(
            &format!("combine-stream/{i}/gzip/seeded"),
            DEFAULT,
            meta_c,
            metadata,
            seq_c,
            &Input::Bytes(gz),
            VsPieces::Exact(seeded_cuts(i as u64, len, 7)),
            VsPieces::Exact(seeded_cuts(i as u64 + 1, len, 5)),
            None,
        );
        let b = bgzf(&plain, 4096);
        let blocks = bgzf_blocks(&b);
        cases.combine_stream(
            &format!("combine-stream/{i}/bgzf/blocks"),
            DEFAULT,
            meta_c,
            metadata,
            seq_c,
            &Input::Bytes(b.clone()),
            VsPieces::Exact(sizes_at(b.len(), &blocks)),
            VsPieces::Uniform(997),
            None,
        );
    }
    if i % 8 == 0 {
        cases.combine_stream(
            &format!("combine-stream/{i}/narrow"),
            NARROW,
            meta_c,
            metadata,
            seq_c,
            sequence,
            VsPieces::Uniform(61),
            VsPieces::Uniform(61),
            None,
        );
    }
}

/// Every convert parity entry replayed as a chunked convert (interface
/// 0.10): in 61-byte or 64 KiB pieces, alternately; a quarter of the plain
/// inputs also as gzip at seeded cuts with empty pieces and as BGZF cut at
/// its block boundaries; an eighth under narrow limits.
fn convert_stream_entry(cases: &mut Cases, i: usize, from_c: i32, input: &Input, to_c: i32) {
    let chunk = if i % 2 == 0 { 61 } else { 65_536 };
    cases.convert_stream(
        &format!("convert-stream/{i}"),
        DEFAULT,
        from_c,
        input,
        to_c,
        VsPieces::Uniform(chunk),
        false,
    );
    let plain = input.bytes();
    if i % 4 == 0 && !plain.starts_with(&[0x1f, 0x8b]) {
        let gz = gzip(&plain);
        let len = gz.len();
        cases.convert_stream(
            &format!("convert-stream/{i}/gzip/seeded"),
            DEFAULT,
            from_c,
            &Input::Bytes(gz),
            to_c,
            VsPieces::Exact(seeded_cuts(i as u64, len, 7)),
            false,
        );
        let b = bgzf(&plain, 512);
        let blocks = bgzf_blocks(&b);
        cases.convert_stream(
            &format!("convert-stream/{i}/bgzf/blocks"),
            DEFAULT,
            from_c,
            &Input::Bytes(b.clone()),
            to_c,
            VsPieces::Exact(sizes_at(b.len(), &blocks)),
            false,
        );
    }
    if i % 8 == 0 {
        cases.convert_stream(
            &format!("convert-stream/{i}/narrow"),
            NARROW,
            from_c,
            input,
            to_c,
            VsPieces::Uniform(61),
            false,
        );
    }
}

/// The chunked convert's own cases (interface 0.10): argument failures (the
/// containers are checked before anything is read), empty inputs and
/// chunks, one-byte chunks, a late header line after a body (`complete`,
/// fed on after it too), gzip faults and members, a high-ratio gzip, a
/// metadata file over `metadata_bytes`, header lines over the in-memory
/// limit, and a stamped file.
fn convert_stream_cases(cases: &mut Cases, yaml: &Input, stamped: &Input, ns: &[u8]) {
    for (i, (from_c, to_c)) in [(0, 6), (5, 0), (42, 6), (5, 42), (-1, 6), (5, -1)]
        .into_iter()
        .enumerate()
    {
        cases.convert_stream(
            &format!("convert-stream/bad-args/{i}"),
            DEFAULT,
            from_c,
            yaml,
            to_c,
            VsPieces::Uniform(61),
            false,
        );
    }
    let empty = Input::Bytes(Vec::new());
    for (from_c, to_c) in [(5, 6), (6, 5), (1, 3), (4, 1), (3, 5), (2, 6)] {
        cases.convert_stream(
            &format!("convert-stream/empty/{from_c}-{to_c}"),
            DEFAULT,
            from_c,
            &empty,
            to_c,
            VsPieces::Exact(vec![0, 0]),
            false,
        );
    }
    let stamped_bytes = stamped.bytes();
    let len = stamped_bytes.len();
    for (label, pieces) in [
        ("c1", VsPieces::Uniform(1)),
        ("c3", VsPieces::Uniform(3)),
        ("whole", VsPieces::Uniform(len.max(1))),
        ("empty-chunks", VsPieces::Exact(seeded_cuts(11, len, 9))),
    ] {
        for to_c in [1, 3, 4, 5, 6] {
            cases.convert_stream(
                &format!("convert-stream/stamped/{label}/{to_c}"),
                DEFAULT,
                1,
                stamped,
                to_c,
                match &pieces {
                    VsPieces::Uniform(n) => VsPieces::Uniform(*n),
                    VsPieces::Exact(sizes) => VsPieces::Exact(sizes.clone()),
                },
                false,
            );
        }
    }
    // A late header line after a body: `complete` from the feed that meets
    // it, then fed on.
    let mut late = stamped_bytes.clone();
    late.extend(b"ACGT\n".repeat(20_000));
    late.extend_from_slice(b";~late: x\n");
    late.extend(b"ACGT\n".repeat(2_000));
    for (label, data) in [("plain", late.clone()), ("gzip", gzip(&late))] {
        for after in [false, true] {
            cases.convert_stream(
                &format!("convert-stream/late/{label}/{after}"),
                DEFAULT,
                1,
                &Input::Bytes(data.clone()),
                5,
                VsPieces::Uniform(4096),
                after,
            );
        }
    }
    // gzip: truncated, a corrupt trailer, members cut at their boundaries,
    // a gzip cut inside its magic, a high-ratio body.
    let g = gzip(&late[..late.len() - 10_000]);
    let truncated = g[..g.len() - 4].to_vec();
    let mut corrupt = g.clone();
    let at = corrupt.len() - 6;
    corrupt[at] ^= 0xff;
    for (label, data) in [("truncated", truncated), ("corrupt", corrupt)] {
        cases.convert_stream(
            &format!("convert-stream/gzip/{label}"),
            DEFAULT,
            1,
            &Input::Bytes(data),
            6,
            VsPieces::Uniform(997),
            false,
        );
    }
    let b = bgzf(&stamped_bytes, 64);
    let blocks = bgzf_blocks(&b);
    cases.convert_stream(
        "convert-stream/bgzf/64",
        DEFAULT,
        1,
        &Input::Bytes(b.clone()),
        6,
        VsPieces::Exact(sizes_at(b.len(), &blocks)),
        false,
    );
    let g = gzip(&stamped_bytes);
    cases.convert_stream(
        "convert-stream/gzip/magic-split",
        DEFAULT,
        1,
        &Input::Bytes(g.clone()),
        5,
        VsPieces::Exact(sizes_at(g.len(), &[1, 2, 3])),
        false,
    );
    cases.convert_stream(
        "convert-stream/gzip/high-ratio",
        DEFAULT,
        1,
        &Input::Bytes(ns.to_vec()),
        5,
        VsPieces::Uniform(65_536),
        false,
    );
    // Metadata: YAML and JSON in pieces, JSON led by blanks (sniffing is
    // not involved: the container is named), over `metadata_bytes`.
    let yaml_bytes = yaml.bytes();
    let mut blank_json = vec![b' '; 70_000];
    blank_json.extend_from_slice(br#"{"schema": "https://w3id.org/fair-bioheaders/fhr/v1.0.0"}"#);
    for (label, options, from_c, data, chunk) in [
        ("yaml", DEFAULT, 5, yaml_bytes.clone(), 7),
        ("yaml/gzip", DEFAULT, 5, gzip(&yaml_bytes), 7),
        (
            "yaml/small-metadata",
            SMALL_METADATA,
            5,
            yaml_bytes.clone(),
            61,
        ),
        ("json/blank-led", DEFAULT, 6, blank_json.clone(), 4096),
        ("json/blank-led/gzip", DEFAULT, 6, gzip(&blank_json), 1000),
    ] {
        cases.convert_stream(
            &format!("convert-stream/metadata/{label}"),
            options,
            from_c,
            &Input::Bytes(data),
            1,
            VsPieces::Uniform(chunk),
            false,
        );
    }
    // Header lines over the in-memory limit and over the narrow header
    // limit (one size of pieces: the order of the two limits depends on the
    // pieces, Tools#319).
    let mut big = Vec::new();
    for k in 0..3000 {
        big.extend_from_slice(format!(";~key{k}: {}\n", "v".repeat(20)).as_bytes());
    }
    big.extend_from_slice(b">s\nACGT\n");
    for (label, options) in [("small-memory", SMALL_MEMORY), ("narrow", NARROW)] {
        cases.convert_stream(
            &format!("convert-stream/big-header/{label}"),
            options,
            1,
            &Input::Bytes(big.clone()),
            5,
            VsPieces::Uniform(4096),
            false,
        );
    }
}

/// A FASTA whose header block is a short line, then a `long`-byte line of
/// letters (from a small LCG, so its gzip is not much shorter), then a record.
fn long_header_fasta(long: usize) -> Vec<u8> {
    let mut out = b";~short: x\n;~note: ".to_vec();
    let mut x = 7u64;
    for _ in 0..long - 9 {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.push(b'a' + ((x >> 33) % 26) as u8);
    }
    out.extend_from_slice(b"\n>s\nACGT\n");
    out
}

/// Tools#319: a header block over both `header_bytes` and
/// `in_memory_decompressed_bytes` reports the limit crossed first in byte
/// order, however it is split. Every stream (verify, validate, strip,
/// SeqCol, vitalStats, the combine stream, convert) at piece sizes around
/// the crossing points and from 1 byte to the whole input, plain and gzip,
/// and every whole-input call, at limits where the header limit is crossed
/// first, where the in-memory one is, and where one byte crosses both; and
/// a 150 KB header line read whole and in 64 KiB pieces. The native
/// harness checks each stream against its whole-input call, and the code
/// against the rule; `tests/limit_order.rs` in the engine sweeps every size.
fn limit_order_cases(cases: &mut Cases) {
    const FHR: &[u8] = b"schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\nschemaVersion: '2.1'\ngenome: G\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: '1'\nmetadataAuthor:\n- name: A\nassemblyAuthor:\n- name: B\ndateCreated: '2022-03-21'\nmasking: soft-masked\n";
    let metadata = Input::Bytes(FHR.to_vec());
    let plain = long_header_fasta(1100);
    let large = long_header_fasta(150_000);
    let mut runs = Vec::new();
    for (label, options, code) in [
        ("header-first", ORDER_HEADER, "LIMIT.header-bytes"),
        (
            "memory-first",
            ORDER_MEMORY,
            "LIMIT.in-memory-decompressed-bytes",
        ),
        ("tie", ORDER_TIE, "LIMIT.header-bytes"),
    ] {
        for (transport, data) in [("plain", plain.clone()), ("gzip", gzip(&plain))] {
            let len = data.len();
            let mut sizes = vec![1, 2, 3, 13, 64, 299, 300, 301, 302, 1000, len - 1, len];
            sizes.retain(|s| *s <= len);
            sizes.dedup();
            runs.push((format!("{label}/{transport}"), options, code, data, sizes));
        }
    }
    for (transport, data) in [("plain", large.clone()), ("gzip", gzip(&large))] {
        let len = data.len();
        runs.push((
            format!("large/{transport}"),
            ORDER_LARGE,
            "LIMIT.in-memory-decompressed-bytes",
            data,
            vec![65_536, len],
        ));
    }
    for (label, options, code, data, sizes) in runs {
        let input = Input::Bytes(data);
        let id = |call: &str| format!("limit-order/{label}/{call}");
        let mut ids = Vec::new();
        for op in [0, 1] {
            cases.verify(&id(&format!("verify/{op}")), options, op, 1, &input);
            ids.push(id(&format!("verify/{op}")));
        }
        cases.strip_with(&id("strip"), options, 1, &input);
        cases.seqcol_with(&id("seqcol"), options, &input);
        cases.vital_stats_with(&id("vital-stats"), options, &input);
        cases.combine(&id("combine"), options, 5, &metadata, 1, &input);
        cases.convert(&id("convert"), options, 1, &input, 5);
        ids.extend(["strip", "seqcol", "vital-stats", "combine", "convert"].map(id));
        for size in sizes {
            for op in [0, 1] {
                cases.stream(
                    &id(&format!("stream/{op}/{size}")),
                    options,
                    op,
                    1,
                    size,
                    &input,
                );
                ids.push(id(&format!("stream/{op}/{size}")));
            }
            cases.strip_stream_with(
                &id(&format!("strip-stream/{size}")),
                options,
                1,
                size,
                &input,
            );
            cases.seqcol_pieces(
                &id(&format!("seqcol-stream/{size}")),
                options,
                Pieces::Uniform(size),
                false,
                &input,
            );
            cases.vital_stats_stream(
                &id(&format!("vital-stats-stream/{size}")),
                options,
                VsPieces::Uniform(size),
                false,
                &input,
            );
            cases.combine_stream(
                &id(&format!("combine-stream/{size}")),
                options,
                5,
                &metadata,
                1,
                &input,
                VsPieces::Uniform(size),
                VsPieces::Uniform(size),
                None,
            );
            cases.convert_stream(
                &id(&format!("convert-stream/{size}")),
                options,
                1,
                &input,
                5,
                VsPieces::Uniform(size),
                false,
            );
            ids.extend(
                [
                    "strip-stream",
                    "seqcol-stream",
                    "vital-stats-stream",
                    "combine-stream",
                    "convert-stream",
                ]
                .map(|call| id(&format!("{call}/{size}"))),
            );
        }
        // Every case reports the rule's limit.
        for case in ids {
            let json = &cases.last_json[&case];
            assert!(json.contains(code), "{case}: {json}");
            let other = if code == "LIMIT.header-bytes" {
                "LIMIT.in-memory-decompressed-bytes"
            } else {
                "LIMIT.header-bytes"
            };
            assert!(!json.contains(other), "{case}: {json}");
        }
    }
    // FHGM frames its carrier under the same limits (the in-memory one
    // included), so it reports what verify reports.
    let mut carrier = b"##gff-version 3\n#~short: x\n#~note: ".to_vec();
    carrier.extend_from_slice(&long_header_fasta(1100)[20..1110]);
    carrier.extend_from_slice(b"\nchr1\t.\tgene\t1\t4\t.\t+\t.\tID=g\n");
    let carrier = Input::Bytes(carrier);
    for (label, options, code) in [
        ("header-first", ORDER_HEADER, "LIMIT.header-bytes"),
        (
            "memory-first",
            ORDER_MEMORY,
            "LIMIT.in-memory-decompressed-bytes",
        ),
        ("tie", ORDER_TIE, "LIMIT.header-bytes"),
    ] {
        let id = format!("limit-order/fhgm/{label}");
        let doc = cases.fhgm(
            &id,
            options,
            &carrier,
            &[],
            api::FHGM_NATIVE,
            api::FHGM_ENABLED,
        );
        assert!(doc.to_string().contains(code), "{id}: {doc}");
        let id = format!("limit-order/fhgm/{label}/verify");
        cases.verify(&id, options, 1, 4, &carrier);
        assert!(cases.last_json[&id].contains(code), "{id}");
    }
    // A metadata file: `metadata_bytes` and the in-memory limit both count
    // the bytes held; the first crossed is reported, `metadata_bytes` on a
    // tie.
    let mut yaml = FHR.to_vec();
    yaml.extend_from_slice(b"description: ");
    yaml.extend_from_slice(&long_header_fasta(700)[20..700]);
    yaml.extend_from_slice(b"\n");
    for (label, options, code, other) in [
        (
            "memory-first",
            ORDER_META_MEMORY,
            "LIMIT.in-memory-decompressed-bytes",
            "LIMIT.metadata-bytes",
        ),
        (
            "tie",
            ORDER_META_TIE,
            "LIMIT.metadata-bytes",
            "LIMIT.in-memory-decompressed-bytes",
        ),
    ] {
        for (transport, data) in [("plain", yaml.clone()), ("gzip", gzip(&yaml))] {
            let input = Input::Bytes(data.clone());
            let id = |call: &str| format!("limit-order/metadata/{label}/{transport}/{call}");
            let mut ids = Vec::new();
            for op in [0, 1] {
                cases.verify(&id(&format!("verify/{op}")), options, op, 5, &input);
                ids.push(id(&format!("verify/{op}")));
            }
            cases.convert(&id("convert"), options, 5, &input, 6);
            ids.push(id("convert"));
            let mut sizes = vec![1, 7, 399, 400, 401, data.len()];
            sizes.retain(|z| *z <= data.len());
            sizes.dedup();
            for size in sizes {
                for op in [0, 1] {
                    cases.stream(
                        &id(&format!("stream/{op}/{size}")),
                        options,
                        op,
                        5,
                        size,
                        &input,
                    );
                    ids.push(id(&format!("stream/{op}/{size}")));
                }
                cases.convert_stream(
                    &id(&format!("convert-stream/{size}")),
                    options,
                    5,
                    &input,
                    6,
                    VsPieces::Uniform(size),
                    false,
                );
                ids.push(id(&format!("convert-stream/{size}")));
            }
            for case in ids {
                let json = &cases.last_json[&case];
                assert!(
                    json.contains(code) && !json.contains(other),
                    "{case}: {json}"
                );
            }
        }
    }
}

/// Every BGZF block boundary of `b`, and one byte either side.
fn bgzf_blocks(b: &[u8]) -> Vec<usize> {
    let mut blocks = Vec::new();
    let mut at = 0;
    while at < b.len() {
        blocks.extend([at.saturating_sub(1), at, at + 1]);
        at += u16::from_le_bytes([b[at + 16], b[at + 17]]) as usize + 1;
    }
    blocks
}

/// The chunked combine's own cases (interface 0.9): the containers checked
/// first, empty inputs, metadata refused at the start, a high-ratio gzip
/// whose writes stop at their budget, gzip faults, GFF3 version lines split
/// at their CR and LF (CR only, CRLF, none, past the header limit), a
/// restamp, and second passes that differ from the first (refused at the
/// finish), that frame differently (a rejection after output), or that are
/// the same bytes compressed.
fn combine_stream_cases(cases: &mut Cases, yaml: &Input, stamped: &Input, ns: &[u8]) {
    let fasta = Input::Bytes(b";~a: b\n>s\nACGT\n".to_vec());
    let empty = Input::Bytes(Vec::new());
    let u = VsPieces::Uniform;
    for (i, (meta_c, seq_c)) in [
        (0, 1),
        (-1, 1),
        (7, 1),
        (5, 0),
        (5, 5),
        (5, 6),
        (5, 42),
        (5, -1),
    ]
    .into_iter()
    .enumerate()
    {
        cases.combine_stream(
            &format!("bad-args/combine-stream/{i}"),
            DEFAULT,
            meta_c,
            yaml,
            seq_c,
            &fasta,
            u(61),
            u(61),
            None,
        );
    }
    for (meta_c, seq_c) in [(5, 1), (6, 3), (1, 1), (4, 4)] {
        let id = format!("empty/combine-stream/{meta_c}-{seq_c}");
        cases.combine_stream(
            &id,
            DEFAULT,
            meta_c,
            &empty,
            seq_c,
            &empty,
            u(61),
            u(61),
            None,
        );
        cases.combine_stream(
            &format!("{id}/metadata"),
            DEFAULT,
            meta_c,
            yaml,
            seq_c,
            &empty,
            u(61),
            u(61),
            None,
        );
    }
    let mut fasta_cuts = Vec::new();
    for size in [1, 2, 3, 7, 61, 65_536] {
        fasta_cuts.push(size);
        cases.combine_stream(
            &format!("combine-stream/inline/c{size}"),
            DEFAULT,
            5,
            yaml,
            1,
            &fasta,
            u(size),
            u(fasta_cuts[fasta_cuts.len() / 2]),
            None,
        );
    }
    cases.combine_stream(
        "combine-stream/inline/empty-chunks",
        DEFAULT,
        5,
        yaml,
        1,
        &fasta,
        VsPieces::Exact(vec![0, 3, 0, 0, 12, 0]),
        VsPieces::Exact(vec![0, 0, 15, 0]),
        None,
    );
    cases.combine_stream(
        "combine-stream/inline/restamp",
        DEFAULT,
        1,
        stamped,
        1,
        stamped,
        u(5),
        u(64),
        None,
    );
    for (label, meta) in [
        ("not-utf8", b"schema: \xff\n".to_vec()),
        ("not-object", b"- a\n- b\n".to_vec()),
        ("not-yaml", b"a: [\n".to_vec()),
    ] {
        cases.combine_stream(
            &format!("combine-stream/metadata/{label}"),
            DEFAULT,
            5,
            &Input::Bytes(meta),
            1,
            &fasta,
            u(61),
            u(61),
            None,
        );
    }
    // A high-ratio gzip: 8 MiB of N lines in a few KiB; each 64 KiB write
    // stops at its budget and the host feeds the rest again.
    for (hash, write) in [(65_536, 65_536), (7, 1 << 20)] {
        cases.combine_stream(
            &format!("combine-stream/gzip/high-ratio/h{hash}/w{write}"),
            DEFAULT,
            5,
            yaml,
            1,
            &Input::Bytes(ns.to_vec()),
            u(hash),
            u(write),
            None,
        );
    }
    let late = gzip(b";~a: b\n>s\nACGT\n;~late: x\n>t\nA\n");
    let good = gzip(b";~a: b\n>s\nACGTACGT\nACGT\n");
    let mut bad_crc = good.clone();
    let at = bad_crc.len() - 8;
    bad_crc[at..at + 4].copy_from_slice(&[0; 4]);
    for (label, data) in [
        ("late-header", late),
        ("truncated", good[..good.len() - 4].to_vec()),
        ("bad-crc", bad_crc),
        ("members", {
            let mut m = Vec::new();
            for piece in b";~a: b\r\n>s\r\nACGT\r\nACGT\r\n".chunks(3) {
                m.extend(gzip(piece));
            }
            m
        }),
    ] {
        for size in [1, 61] {
            cases.combine_stream(
                &format!("combine-stream/gzip/{label}/c{size}"),
                DEFAULT,
                5,
                yaml,
                1,
                &Input::Bytes(data.clone()),
                u(size),
                u(3),
                None,
            );
        }
    }
    // GFF3: the version line kept first, its end split from the rest; the
    // record is an FHGFF3 file's own header.
    let fhgff3 = Input::Path(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/r4-current/fhgff3/annotation.fhgff3.gff3"),
    );
    let mut long_data = b"chr1\t".to_vec();
    long_data.extend(std::iter::repeat_n(b'x', 2_000));
    long_data.push(b'\n');
    let mut blanks = b"##gff-version 3".to_vec();
    blanks.extend(std::iter::repeat_n(b' ', 2_000));
    blanks.extend_from_slice(b"\nchr1\n");
    let gff3: [(&str, Vec<u8>); 8] = [
        ("lf", b"##gff-version 3\nchr1\t.\tgene\n".to_vec()),
        ("crlf", b"##gff-version 3\r\nchr1\t.\tgene\r\n".to_vec()),
        ("cr", b"##gff-version 3\rchr1\t.\tgene\r".to_vec()),
        ("cr-end", b"##gff-version 3\r".to_vec()),
        ("no-end", b"##gff-version 3".to_vec()),
        ("not-a-version", b"chr1\t.\tgene\n".to_vec()),
        ("long-data-line", long_data),
        ("version-and-blanks", blanks),
    ];
    for (label, data) in gff3 {
        let at_ends: Vec<usize> = data
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\r' || **b == b'\n')
            .flat_map(|(k, _)| [k, k + 1])
            .collect();
        let input = Input::Bytes(data.clone());
        for (options, tag) in [(DEFAULT, "default"), (NARROW, "narrow")] {
            cases.combine_stream(
                &format!("combine-stream/gff3/{label}/{tag}/eol"),
                options,
                4,
                &fhgff3,
                4,
                &input,
                VsPieces::Exact(sizes_at(data.len(), &at_ends)),
                u(1),
                None,
            );
        }
        cases.combine_stream(
            &format!("combine-stream/gff3/{label}/gzip"),
            DEFAULT,
            4,
            &fhgff3,
            4,
            &Input::Bytes(gzip(&data)),
            u(1),
            u(61),
            None,
        );
    }
    // Second passes that are not the first.
    let base = b";~a: b\n>s\nACGT\n>t\nGG\n".to_vec();
    let input = Input::Bytes(base.clone());
    for (label, second) in [
        ("changed", b";~a: b\n>s\nACGA\n>t\nGG\n".to_vec()),
        ("longer", b";~a: b\n>s\nACGT\n>t\nGGG\n".to_vec()),
        ("shorter", b";~a: b\n>s\nACGT\n".to_vec()),
        ("empty", Vec::new()),
        (
            "other-header",
            b";~other: header\n>s\nACGT\n>t\nGG\n".to_vec(),
        ),
        ("gzip-of-same", gzip(&base)),
        ("late-header", b";~a: b\n>s\nACGT\n;~late: x\n".to_vec()),
    ] {
        let len = second.len();
        cases.combine_stream(
            &format!("combine-stream/second/{label}"),
            DEFAULT,
            5,
            yaml,
            1,
            &input,
            u(5),
            VsPieces::Exact(sizes_at(len, &[len / 2])),
            Some(&Input::Bytes(second)),
        );
    }
}

fn gzip_best(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// BGZF: gzip members with the `BC` extra field, then the EOF block.
fn bgzf(data: &[u8], block: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pieces: Vec<&[u8]> = data.chunks(block).collect();
    pieces.push(b"");
    for piece in pieces {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(piece).unwrap();
        let body = encoder.finish().unwrap();
        let size = 12 + 6 + body.len() + 8;
        out.extend_from_slice(b"\x1f\x8b\x08\x04\x00\x00\x00\x00\x00\xff\x06\x00BC\x02\x00");
        out.extend_from_slice(&u16::try_from(size - 1).unwrap().to_le_bytes());
        out.extend_from_slice(&body);
        let mut crc = flate2::Crc::new();
        crc.update(piece);
        out.extend_from_slice(&crc.sum().to_le_bytes());
        out.extend_from_slice(&u32::try_from(piece.len()).unwrap().to_le_bytes());
    }
    out
}

/// Distinct verify inputs of `seqcol-parity.json` and
/// `vitalstats-parity.json`, and the total case count (see `pins`).
const SEQCOL_INPUTS: usize = 755;
const VITALSTATS_INPUTS: usize = 608;
/// The successes of `combine-parity.json` and `convert-parity.json`.
const COMBINE_WRITTEN: usize = 403;
const CONVERT_WRITTEN: usize = 1129;
const CASES: u64 = 44709;
