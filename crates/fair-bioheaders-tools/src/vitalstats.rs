// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `vitalStats` from FASTA (Tools#214, W2, inventory row 7): a port of the
//! reference `bioheaders metadata --stats-from` statistics
//! (Tools-Python `bioheaders/metadata.py` `FastaStats`, `nx_lx`,
//! `gc_percent`, `fasta_stats`).
//!
//! The FASTA is read without its FHR header (the strip pipeline, gzip/BGZF
//! decoded). Records start at a `>` line, `;` lines are comments, CR is a
//! line end, whitespace is ignored and every other byte must be an IUPAC
//! nucleotide code. Scaffolds are records with bases; contigs are the runs
//! between `N` gaps (case-insensitive). N50/L50/N90/L90 use exact integer
//! thresholds; `gcContent` is `100 * GC / ACGTU` rounded half up to
//! hundredths in integers. Memory grows with the number of contigs and
//! scaffolds only (8 bytes each, held in two lists that grow by doubling:
//! up to about 16 bytes a length after a doubling, about 24 while a list
//! moves to its larger buffer).
//!
//! The streamed form is a push state machine, [`VitalStatsStream`]
//! ([`Engine::vital_stats_stream`]): the caller pushes the file's bytes in
//! chunks of any size and gets the result [`Engine::vital_stats_reader`]
//! gives for the whole file, which is now built on it (as is
//! [`Engine::vital_stats_bytes`]). Its memory is bounded independently of
//! the input's size apart from those two lists: one window of decompressed
//! input (1 MiB) and the payload stripped from it, the gzip decoder, the
//! header block the framer holds (bounded by the engine's header limits)
//! and a record name of at most 512 bytes.
//!
//! Messages are the reference's without its `--stats-from: ` option prefix,
//! which is the host CLI's.

use crate::Container;
use crate::engine::Engine;
use crate::report::Diagnostic;
use crate::room_mark::TryGrow;
use crate::strip::{StripError, StripPump};
use crate::value::{Number, Value};
use std::io::{Read, Write};

/// The computed statistics (the `vitalStats` fields `--stats-from` fills).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VitalStats {
    /// Bases in all records.
    pub total_base_pairs: u64,
    /// Contigs (runs between N gaps).
    pub number_contigs: u64,
    /// Records with bases.
    pub number_scaffolds: u64,
    /// Contig N50, L50, N90, L90; `None` when there are no contigs (all N).
    pub contig_nx: Option<[u64; 4]>,
    /// Scaffold N50, L50, N90, L90.
    pub scaffold_nx: [u64; 4],
    /// GC content in hundredths of a percent; `None` without A/C/G/T/U.
    pub gc_hundredths: Option<u64>,
}

impl VitalStats {
    /// The `vitalStats` object in the reference's key order. `gcContent` is
    /// the decimal `hundredths / 100`, which the serializers write as the
    /// reference's float does.
    pub fn to_value(&self) -> Value {
        let int = |n: u64| Value::Number(Number::parse_int(&n.to_string()).expect("digits"));
        let mut items = vec![
            ("totalBasePairs", int(self.total_base_pairs)),
            ("numberContigs", int(self.number_contigs)),
            ("numberScaffolds", int(self.number_scaffolds)),
        ];
        if let Some([n50, l50, n90, l90]) = self.contig_nx {
            items.extend([
                ("N50", int(n50)),
                ("L50", int(l50)),
                ("N90", int(n90)),
                ("L90", int(l90)),
            ]);
        }
        let [n50, l50, n90, l90] = self.scaffold_nx;
        items.extend([
            ("scaffoldN50", int(n50)),
            ("scaffoldL50", int(l50)),
            ("scaffoldN90", int(n90)),
            ("scaffoldL90", int(l90)),
        ]);
        if let Some(h) = self.gc_hundredths {
            let text = format!("{}.{:02}", h / 100, h % 100);
            items.push((
                "gcContent",
                Value::Number(Number::parse_decimal(&text).expect("decimal")),
            ));
        }
        Value::Object(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }
}

/// Why statistics could not be computed.
#[derive(Clone, Debug)]
pub enum VitalStatsError {
    /// The FASTA's header framing was rejected (strip's diagnostic).
    Framing(Box<Diagnostic>),
    /// The sequence data cannot give statistics (the reference's message,
    /// without the `--stats-from: ` prefix).
    Data(String),
    /// A call-level failure.
    Engine(crate::EngineError),
    /// Memory ran out computing the statistics: a condition of the host,
    /// not of the input (the bindings report it as a call failure:
    /// `FH_E_RANGE`, Python `MemoryError`). Natively it is reached only
    /// when an allocation fails, which before was an abort; in Wasm also
    /// when working room for the next step cannot be reserved
    /// ([`VitalStatsStream`]).
    OutOfMemory(String),
}

impl From<StripError> for VitalStatsError {
    fn from(error: StripError) -> VitalStatsError {
        match error {
            StripError::Framing { diagnostic, .. } => VitalStatsError::Framing(diagnostic),
            StripError::Engine(e) => e.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InLine {
    No,
    Name,
    Comment,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)
}

fn is_eol(b: u8) -> bool {
    matches!(b, b'\n' | b'\r')
}

/// A sequence byte's class: [`WS`], [`GAP`] (N), [`GC`], [`AT`] (A, T,
/// U), [`OTHER`] (the other IUPAC codes) or [`STRAY`]; case-insensitive.
const fn classes() -> [u8; 256] {
    let mut table = [STRAY; 256];
    let ws = b" \t\r\n\x0b\x0c";
    let mut i = 0;
    while i < ws.len() {
        table[ws[i] as usize] = WS;
        i += 1;
    }
    let codes = b"ACGTUNRYSWKMBDHV";
    let mut i = 0;
    while i < codes.len() {
        let class = match codes[i] {
            b'N' => GAP,
            b'G' | b'C' => GC,
            b'A' | b'T' | b'U' => AT,
            _ => OTHER,
        };
        table[codes[i] as usize] = class;
        table[codes[i].to_ascii_lowercase() as usize] = class;
        i += 1;
    }
    table
}

const WS: u8 = 0;
const GAP: u8 = 1;
const GC: u8 = 2;
const AT: u8 = 3;
const OTHER: u8 = 4;
const STRAY: u8 = 5;
static CLASS: [u8; 256] = classes();

/// Why feeding stopped: the input's (a message) or the host's.
enum Stop {
    Data(String),
    OutOfMemory,
}

/// The message of [`VitalStatsError::OutOfMemory`].
fn out_of_memory_message() -> String {
    "memory ran out computing vitalStats (the contig and scaffold length lists grow with the \
     number of records and N gaps); use a host with more memory, or read the input in chunks \
     if it was passed whole"
        .to_owned()
}

/// Working room reserved and released (in Wasm only, where memory only
/// grows) before each push, each 1 MiB window of the input and the finish,
/// and after each growth of a length list: what those steps allocate
/// infallibly (the gzip decoder, about 110 KiB, made at the first push of
/// a gzip input; record names in messages; the framer's few bytes of
/// state; the binding's result) is then there, so memory that runs out is
/// [`VitalStatsError::OutOfMemory`], never an abort.
pub const ROOM: usize = 256 << 10;

/// Whether the working room fits (always, natively).
fn room() -> bool {
    !crate::combine::room::RESERVED || crate::strip::reserve_and_release(ROOM)
}

/// [`room`] beside `buffer`, which just grew; without it the buffer is given
/// back (the statistics fail), so the error has the memory it took.
fn room_beside<T>(buffer: &mut Vec<T>) -> bool {
    let had = room();
    if !had {
        *buffer = Vec::new();
    }
    had
}

/// Push `length` onto `list`, growing it fallibly (amortized doubling, as
/// `Vec::push`), with [`ROOM`] still free after a growth.
fn push_length(list: &mut Vec<u64>, length: u64) -> Result<(), Stop> {
    if list.len() == list.capacity() && (list.try_grow(1).is_err() || !room_beside(list)) {
        return Err(Stop::OutOfMemory);
    }
    list.push(length);
    Ok(())
}

/// The streaming computer (`FastaStats`). Feed the FASTA without its header
/// in chunks of any size, then call [`FastaStats::result`]. It copies no
/// input: CR ends a line as LF does, and whitespace is skipped in place.
#[derive(Clone, Debug)]
pub struct FastaStats {
    contigs: Vec<u64>,
    scaffolds: Vec<u64>,
    gc: u64,
    acgt: u64,
    records: u64,
    empty_records: u64,
    empty_names: Vec<String>,
    line_start: bool,
    in_line: InLine,
    in_record: bool,
    name: Vec<u8>,
    length: u64,
    contig: u64,
    /// Memory ran out: the length lists are not whole, and every later call
    /// says so again.
    out_of_memory: bool,
}

impl Default for FastaStats {
    fn default() -> Self {
        FastaStats::new()
    }
}

/// The most of a record's name kept for messages: the first 256 bytes
/// and at most 255 more from the same piece.
const NAME_BYTES: usize = 512;

impl FastaStats {
    /// A new computer.
    pub fn new() -> FastaStats {
        FastaStats {
            contigs: Vec::new(),
            scaffolds: Vec::new(),
            gc: 0,
            acgt: 0,
            records: 0,
            empty_records: 0,
            empty_names: Vec::new(),
            line_start: true,
            in_line: InLine::No,
            in_record: false,
            name: Vec::with_capacity(NAME_BYTES),
            length: 0,
            contig: 0,
            out_of_memory: false,
        }
    }

    /// Latch `result`'s out of memory.
    fn latch<T>(&mut self, result: Result<T, Stop>) -> Result<T, Stop> {
        self.out_of_memory |= matches!(result, Err(Stop::OutOfMemory));
        result
    }

    fn close_contig(&mut self) -> Result<(), Stop> {
        if self.contig > 0 {
            push_length(&mut self.contigs, self.contig)?;
            self.contig = 0;
        }
        Ok(())
    }

    fn close_record(&mut self) -> Result<(), Stop> {
        if !self.in_record {
            return Ok(());
        }
        self.close_contig()?;
        if self.length > 0 {
            push_length(&mut self.scaffolds, self.length)?;
        } else {
            self.empty_records += 1;
            if self.empty_names.len() < 5 {
                self.empty_names.push(self.label());
            }
        }
        self.in_record = false;
        Ok(())
    }

    /// The record name for messages: the first whitespace-separated word of
    /// its first 80 name bytes, as Python's `repr` of the UTF-8 text.
    fn label(&self) -> String {
        let head = &self.name[..self.name.len().min(80)];
        match head.split(|b| is_ws(*b)).find(|w| !w.is_empty()) {
            Some(word) => crate::yaml::py_repr(&String::from_utf8_lossy(word)),
            None => "(unnamed)".to_owned(),
        }
    }

    /// Sequence bytes (whitespace skipped in place).
    fn sequence(&mut self, data: &[u8]) -> Result<(), Stop> {
        let mut text = data.iter().copied().filter(|b| CLASS[*b as usize] != WS);
        let Some(first) = text.next() else {
            return Ok(());
        };
        if !self.in_record {
            // The first six bytes that are not whitespace hold any magic.
            let mut head = [first; 6];
            let mut n = 1;
            for (slot, b) in head[1..].iter_mut().zip(text) {
                *slot = b;
                n += 1;
            }
            let head = &head[..n];
            for (magic, name) in [
                (&b"BZh"[..], "bzip2"),
                (&b"\xfd7zXZ\x00"[..], "xz"),
                (&b"\x28\xb5\x2f\xfd"[..], "zstd"),
            ] {
                if head.starts_with(magic) {
                    return Err(Stop::Data(format!(
                        "the input looks {name}-compressed; only gzip and BGZF are read"
                    )));
                }
            }
            return Err(Stop::Data(
                "sequence data before the first '>' record".to_owned(),
            ));
        }
        if let Some(stray) = data.iter().find(|b| CLASS[**b as usize] == STRAY) {
            // Python: repr(chr(byte)), the byte read as a Latin-1 code point.
            let shown = crate::yaml::py_repr(&char::from(*stray).to_string());
            return Err(Stop::Data(format!(
                "record {} holds {shown}, which is not an IUPAC nucleotide code; vitalStats are \
                 computed for nucleotide FASTA only",
                self.label()
            )));
        }
        // Contigs are the runs between N gaps; GC over A, C, G, T, U.
        for &b in data {
            match CLASS[b as usize] {
                WS => continue,
                GAP => self.close_contig()?,
                class => {
                    self.contig += 1;
                    match class {
                        GC => {
                            self.gc += 1;
                            self.acgt += 1;
                        }
                        AT => self.acgt += 1,
                        _ => {}
                    }
                }
            }
            self.length += 1;
        }
        Ok(())
    }

    /// Feed the next bytes. Memory that runs out (an allocation that
    /// fails, which before aborted) is an error with
    /// [`VitalStatsError::OutOfMemory`]'s message.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<(), String> {
        self.push(chunk).map_err(|stop| match stop {
            Stop::Data(message) => message,
            Stop::OutOfMemory => out_of_memory_message(),
        })
    }

    fn push(&mut self, chunk: &[u8]) -> Result<(), Stop> {
        if self.out_of_memory {
            return Err(Stop::OutOfMemory);
        }
        let result = self.read(chunk);
        self.latch(result)
    }

    fn read(&mut self, chunk: &[u8]) -> Result<(), Stop> {
        let size = chunk.len();
        let mut position = 0;
        while position < size {
            let state = self.in_line;
            if state != InLine::No {
                let end = memchr::memchr2(b'\n', b'\r', &chunk[position..]).map(|i| i + position);
                let stop = end.unwrap_or(size);
                if state == InLine::Name && self.name.len() < 256 {
                    let upto = stop.min(position + 256);
                    self.name.extend_from_slice(&chunk[position..upto]);
                }
                let Some(end) = end else {
                    return Ok(());
                };
                self.in_line = InLine::No;
                self.line_start = true;
                position = end + 1;
                continue;
            }
            if self.line_start && matches!(chunk[position], b'>' | b';') {
                if chunk[position] == b'>' {
                    self.close_record()?;
                    self.records += 1;
                    self.in_record = true;
                    self.length = 0;
                    self.name.clear();
                    self.in_line = InLine::Name;
                } else {
                    self.in_line = InLine::Comment;
                }
                position += 1;
                continue;
            }
            // Sequence up to the next line that starts a record or a comment.
            let mut found = None;
            let mut from = position;
            while let Some(i) = memchr::memchr2(b'\n', b'\r', &chunk[from..]) {
                let at = from + i;
                if matches!(chunk.get(at + 1), Some(b'>' | b';')) {
                    found = Some(at);
                    break;
                }
                from = at + 1;
            }
            match found {
                None => {
                    self.sequence(&chunk[position..])?;
                    self.line_start = chunk.last().is_some_and(|b| is_eol(*b));
                    return Ok(());
                }
                Some(end) => {
                    self.sequence(&chunk[position..=end])?;
                    self.line_start = true;
                    position = end + 1;
                }
            }
        }
        Ok(())
    }

    /// The statistics, or the reference's failure without sequence. The
    /// length lists are sorted in place (no copy).
    pub fn result(&mut self) -> Result<VitalStats, String> {
        self.finish().map_err(|stop| match stop {
            Stop::Data(message) => message,
            Stop::OutOfMemory => out_of_memory_message(),
        })
    }

    fn finish(&mut self) -> Result<VitalStats, Stop> {
        if self.out_of_memory {
            return Err(Stop::OutOfMemory);
        }
        let closed = self.close_record();
        self.latch(closed)?;
        if self.records == 0 {
            return Err(Stop::Data("the FASTA holds no '>' records".to_owned()));
        }
        if self.scaffolds.is_empty() {
            return Err(Stop::Data("the FASTA records hold no bases".to_owned()));
        }
        Ok(VitalStats {
            total_base_pairs: self.scaffolds.iter().sum(),
            number_contigs: self.contigs.len() as u64,
            number_scaffolds: self.scaffolds.len() as u64,
            contig_nx: (!self.contigs.is_empty()).then(|| nx_lx_in_place(&mut self.contigs)),
            scaffold_nx: nx_lx_in_place(&mut self.scaffolds),
            gc_hundredths: (self.acgt > 0).then(|| gc_hundredths(self.gc, self.acgt)),
        })
    }

    /// The reference's warning about records without bases, if any.
    pub fn warnings(&self) -> Vec<String> {
        if self.empty_records == 0 {
            return Vec::new();
        }
        let more = self.empty_records - self.empty_names.len() as u64;
        let mut names = self.empty_names.join(", ");
        if more > 0 {
            names.push_str(&format!(" and {more} more"));
        }
        vec![format!(
            "{} record(s) without bases are not counted as scaffolds: {names}",
            self.empty_records
        )]
    }
}

/// `100 * gc / acgt` in hundredths, halves rounded up, in integers.
pub fn gc_hundredths(gc: u64, acgt: u64) -> u64 {
    ((20000 * gc as u128 + acgt as u128) / (2 * acgt as u128)) as u64
}

/// `(N50, L50, N90, L90)` with exact integer thresholds.
pub fn nx_lx(lengths: &[u64]) -> [u64; 4] {
    nx_lx_in_place(&mut lengths.to_vec())
}

/// [`nx_lx`], sorting `lengths` in place (longest first).
fn nx_lx_in_place(lengths: &mut [u64]) -> [u64; 4] {
    lengths.sort_unstable_by(|a, b| b.cmp(a));
    let ordered = &*lengths;
    let total: u128 = ordered.iter().map(|n| *n as u128).sum();
    let mut result = [0u64; 4];
    let mut wanted = [50u128, 90].into_iter().peekable();
    let mut slot = 0;
    let mut cumulative: u128 = 0;
    for (count, length) in ordered.iter().enumerate() {
        cumulative += *length as u128;
        while let Some(w) = wanted.peek() {
            if cumulative * 100 >= w * total {
                result[slot] = *length;
                result[slot + 1] = count as u64 + 1;
                slot += 2;
                wanted.next();
            } else {
                break;
            }
        }
        if wanted.peek().is_none() {
            break;
        }
    }
    result
}

/// The reference's read size (`read_chunks`, `CHUNK_SIZE = 2**20`): it
/// checks each chunk of decompressed input for a late header line before
/// any of the chunk's data reaches the statistics, so a framing error
/// anywhere in a chunk wins over a data error earlier in it.
pub const REFERENCE_CHUNK: usize = 1 << 20;

/// The most the sink's buffer grows to by doubling: one window's payload
/// (and the few bytes the framer held from the window before).
const SINK_BYTES: usize = REFERENCE_CHUNK + (64 << 10);

/// A strip sink that holds one reference chunk's stripped bytes and feeds
/// them to the statistics when the strip stage flushes (the chunk framed
/// cleanly). Its buffer grows fallibly.
struct Sink {
    stats: FastaStats,
    held: Vec<u8>,
    /// The first data error (the reference's message).
    error: Option<String>,
    /// Memory ran out (the buffer, a length list or the working room).
    out_of_memory: bool,
}

fn sink_stopped() -> std::io::Error {
    std::io::Error::other("vitalStats stopped")
}

impl Write for Sink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.error.is_some() || self.out_of_memory {
            return Err(sink_stopped());
        }
        let needed = self.held.len() + data.len();
        if needed > self.held.capacity() {
            let target = self
                .held
                .capacity()
                .saturating_mul(2)
                .min(SINK_BYTES)
                .max(needed);
            // With the working room still free after it, as for a length
            // list: the growth may have taken the room reserved before.
            if self.held.try_grow_exact(target - self.held.len()).is_err()
                || !room_beside(&mut self.held)
            {
                self.out_of_memory = true;
                return Err(sink_stopped());
            }
        }
        self.held.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.error.is_none() && !self.out_of_memory {
            if !room() {
                self.out_of_memory = true;
            } else if let Err(stop) = self.stats.push(&self.held) {
                match stop {
                    Stop::Data(message) => self.error = Some(message),
                    Stop::OutOfMemory => self.out_of_memory = true,
                }
            }
        }
        self.held.clear();
        if self.error.is_some() || self.out_of_memory {
            return Err(sink_stopped());
        }
        Ok(())
    }
}

/// `vitalStats` pushed in chunks ([`Engine::vital_stats_stream`]): the
/// push form of [`Engine::vital_stats_reader`], which is built on it.
///
/// [`VitalStatsStream::update`] takes the FASTA's bytes (FHR header and
/// all, gzip/BGZF or plain) in chunks of any size, empty ones included;
/// [`VitalStatsStream::finish`] gives the statistics and warnings, or the
/// failure, that [`Engine::vital_stats_reader`] gives for the
/// concatenated chunks, however they were split. The input is framed in
/// the reference's 1 MiB windows of decompressed bytes, so a late header
/// line wins over a data error earlier in its window and loses to one in
/// an earlier window, as there.
///
/// A verdict ([`VitalStatsError::Framing`], [`VitalStatsError::Data`]) can
/// be known before the end: `update` then returns it, and so do every
/// later `update` and `finish` (nothing more is read). Any other failure
/// ([`VitalStatsError::OutOfMemory`], [`VitalStatsError::Engine`]) also
/// stops the stream for good: later calls return the same error. A stream
/// is never left half-updated: dropping it at any point is safe.
pub struct VitalStatsStream {
    pump: Option<StripPump<Sink>>,
    failed: Option<VitalStatsError>,
}

impl VitalStatsStream {
    /// The stream's failure from the strip stage's error, judged by what
    /// stopped it: the statistics' data error first (it stopped the pump at
    /// the window that found it), then memory, then the strip stage's own.
    fn classify(pump: &mut StripPump<Sink>, error: StripError) -> VitalStatsError {
        let out_of_memory = pump.out_of_memory();
        let sink = pump.writer_mut();
        if let Some(message) = sink.error.take() {
            return VitalStatsError::Data(message);
        }
        if sink.out_of_memory || out_of_memory {
            let error = Err::<(), _>(error);
            return VitalStatsError::OutOfMemory(
                crate::strip::decoder_memory_of(&error).unwrap_or_else(out_of_memory_message),
            );
        }
        VitalStatsError::from(error)
    }

    /// Push the next bytes of the input.
    pub fn update(&mut self, chunk: &[u8]) -> Result<(), VitalStatsError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if chunk.is_empty() {
            return Ok(());
        }
        let pump = self.pump.as_mut().expect("an open stream has its pump");
        let pushed = crate::engine::guard(|| {
            if !room() {
                return Err(VitalStatsError::OutOfMemory(out_of_memory_message()));
            }
            // While the transport is undecided its first bytes are
            // buffered; one byte at a time then, so a large chunk after a
            // one-byte one is not copied into that buffer.
            let mut rest = chunk;
            while pump.sniffing() && !rest.is_empty() {
                pump.push_input(Some(&rest[..1]))
                    .map_err(|e| Self::classify(pump, e))?;
                rest = &rest[1..];
            }
            if !rest.is_empty() {
                pump.push_input(Some(rest))
                    .map_err(|e| Self::classify(pump, e))?;
            }
            Ok(())
        });
        if let Err(e) = pushed {
            self.pump = None;
            self.failed = Some(e.clone());
            return Err(e);
        }
        Ok(())
    }

    /// End of input: the statistics and the reference's warnings.
    pub fn finish(mut self) -> Result<(VitalStats, Vec<String>), VitalStatsError> {
        if let Some(e) = self.failed.take() {
            return Err(e);
        }
        let mut pump = self.pump.take().expect("an open stream has its pump");
        crate::engine::guard(|| {
            if !room() {
                return Err(VitalStatsError::OutOfMemory(out_of_memory_message()));
            }
            pump.push_input(None)
                .map_err(|e| Self::classify(&mut pump, e))?;
            let mut stats = pump.into_writer().stats;
            let result = stats.finish().map_err(|stop| match stop {
                Stop::Data(message) => VitalStatsError::Data(message),
                Stop::OutOfMemory => VitalStatsError::OutOfMemory(out_of_memory_message()),
            })?;
            Ok((result, stats.warnings()))
        })
    }
}

impl Engine {
    /// A `vitalStats` stream ([`VitalStatsStream`]): push a FASTA (its FHR
    /// header skipped, gzip/BGZF decoded) in chunks.
    pub fn vital_stats_stream(&self) -> Result<VitalStatsStream, VitalStatsError> {
        crate::engine::guard(|| {
            let sink = Sink {
                stats: FastaStats::new(),
                held: Vec::new(),
                error: None,
                out_of_memory: false,
            };
            let pump = StripPump::new(self, Container::Fasta, sink)?
                .fallible()
                .windowed(REFERENCE_CHUNK);
            Ok(VitalStatsStream {
                pump: Some(pump),
                failed: None,
            })
        })
    }

    /// `vitalStats` of a FASTA (its FHR header skipped, gzip/BGZF decoded),
    /// streamed; returns the statistics and the reference's warnings. It
    /// reads 64 KiB at a time into a [`VitalStatsStream`]; a read error is
    /// [`VitalStatsError::Engine`], and nothing more is read once a verdict
    /// is known.
    pub fn vital_stats_reader<R: Read>(
        &self,
        mut reader: R,
    ) -> Result<(VitalStats, Vec<String>), VitalStatsError> {
        crate::engine::guard(|| {
            let mut stream = self.vital_stats_stream()?;
            let mut buffer = vec![0u8; 1 << 16];
            loop {
                let read = reader
                    .read(&mut buffer)
                    .map_err(|e| crate::EngineError::io(&e))?;
                if read == 0 {
                    break;
                }
                stream.update(&buffer[..read])?;
            }
            stream.finish()
        })
    }

    /// [`Engine::vital_stats_reader`] over bytes: one [`VitalStatsStream`]
    /// update of the whole input (framed where it lies, not copied).
    pub fn vital_stats_bytes(
        &self,
        input: &[u8],
    ) -> Result<(VitalStats, Vec<String>), VitalStatsError> {
        crate::engine::guard(|| {
            let mut stream = self.vital_stats_stream()?;
            stream.update(input)?;
            stream.finish()
        })
    }
}

impl From<crate::EngineError> for VitalStatsError {
    fn from(error: crate::EngineError) -> VitalStatsError {
        match crate::gzip::decoder_memory(&error) {
            Some(message) => VitalStatsError::OutOfMemory(message),
            None => VitalStatsError::Engine(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gc_rounds_half_up() {
        assert_eq!(gc_hundredths(1, 32), 313); // 3.125 -> 3.13
        assert_eq!(gc_hundredths(1, 3), 3333);
        assert_eq!(gc_hundredths(2, 3), 6667);
        assert_eq!(gc_hundredths(4, 4), 10000);
    }

    /// The statistics as they were before the push form (origin/main at
    /// 6bc9e63, `FastaStats` verbatim): the oracle for the in-place
    /// rewrite (CR found in place, whitespace skipped in place, the lists
    /// sorted in place).
    mod legacy {
        use super::super::{VitalStats, gc_hundredths, nx_lx};

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum InLine {
            No,
            Name,
            Comment,
        }

        fn is_ws(b: u8) -> bool {
            matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)
        }

        fn is_nucleotide(b: u8) -> bool {
            b"ACGTUNRYSWKMBDHVacgtunryswkmbdhv".contains(&b)
        }

        /// The streaming computer (`FastaStats`). Feed the FASTA without its header
        /// in chunks of any size, then call [`FastaStats::result`].
        #[derive(Clone, Debug)]
        pub struct FastaStats {
            contigs: Vec<u64>,
            scaffolds: Vec<u64>,
            gc: u64,
            acgt: u64,
            records: u64,
            empty_records: u64,
            empty_names: Vec<String>,
            line_start: bool,
            in_line: InLine,
            in_record: bool,
            name: Vec<u8>,
            length: u64,
            contig: u64,
        }

        impl Default for FastaStats {
            fn default() -> Self {
                FastaStats::new()
            }
        }

        impl FastaStats {
            /// A new computer.
            pub fn new() -> FastaStats {
                FastaStats {
                    contigs: Vec::new(),
                    scaffolds: Vec::new(),
                    gc: 0,
                    acgt: 0,
                    records: 0,
                    empty_records: 0,
                    empty_names: Vec::new(),
                    line_start: true,
                    in_line: InLine::No,
                    in_record: false,
                    name: Vec::new(),
                    length: 0,
                    contig: 0,
                }
            }

            fn close_contig(&mut self) {
                if self.contig > 0 {
                    self.contigs.push(self.contig);
                    self.contig = 0;
                }
            }

            fn close_record(&mut self) {
                if !self.in_record {
                    return;
                }
                self.close_contig();
                if self.length > 0 {
                    self.scaffolds.push(self.length);
                } else {
                    self.empty_records += 1;
                    if self.empty_names.len() < 5 {
                        self.empty_names.push(self.label());
                    }
                }
                self.in_record = false;
            }

            /// The record name for messages: the first whitespace-separated word of
            /// its first 80 name bytes, as Python's `repr` of the UTF-8 text.
            fn label(&self) -> String {
                let head = &self.name[..self.name.len().min(80)];
                match head.split(|b| is_ws(*b)).find(|w| !w.is_empty()) {
                    Some(word) => crate::yaml::py_repr(&String::from_utf8_lossy(word)),
                    None => "(unnamed)".to_owned(),
                }
            }

            fn sequence(&mut self, data: &[u8]) -> Result<(), String> {
                let data: Vec<u8> = data.iter().copied().filter(|b| !is_ws(*b)).collect();
                if data.is_empty() {
                    return Ok(());
                }
                if !self.in_record {
                    for (magic, name) in [
                        (&b"BZh"[..], "bzip2"),
                        (&b"\xfd7zXZ\x00"[..], "xz"),
                        (&b"\x28\xb5\x2f\xfd"[..], "zstd"),
                    ] {
                        if data.starts_with(magic) {
                            return Err(format!(
                                "the input looks {name}-compressed; only gzip and BGZF are read"
                            ));
                        }
                    }
                    return Err("sequence data before the first '>' record".to_owned());
                }
                if let Some(stray) = data.iter().find(|b| !is_nucleotide(**b)) {
                    // Python: repr(chr(byte)), the byte read as a Latin-1 code point.
                    let shown = crate::yaml::py_repr(&char::from(*stray).to_string());
                    return Err(format!(
                        "record {} holds {shown}, which is not an IUPAC nucleotide code; vitalStats are \
                         computed for nucleotide FASTA only",
                        self.label()
                    ));
                }
                self.length += data.len() as u64;
                // Contigs are the runs between N gaps; GC over A, C, G, T, U.
                for &b in &data {
                    match b.to_ascii_uppercase() {
                        b'N' => self.close_contig(),
                        upper => {
                            self.contig += 1;
                            match upper {
                                b'G' | b'C' => {
                                    self.gc += 1;
                                    self.acgt += 1;
                                }
                                b'A' | b'T' | b'U' => self.acgt += 1,
                                _ => {}
                            }
                        }
                    }
                }
                Ok(())
            }

            /// Feed the next bytes.
            pub fn feed(&mut self, chunk: &[u8]) -> Result<(), String> {
                let chunk: Vec<u8> = chunk
                    .iter()
                    .map(|b| if *b == b'\r' { b'\n' } else { *b })
                    .collect();
                let size = chunk.len();
                let mut position = 0;
                while position < size {
                    let state = self.in_line;
                    if state != InLine::No {
                        let end = memchr::memchr(b'\n', &chunk[position..]).map(|i| i + position);
                        let stop = end.unwrap_or(size);
                        if state == InLine::Name && self.name.len() < 256 {
                            let upto = stop.min(position + 256);
                            self.name.extend_from_slice(&chunk[position..upto]);
                        }
                        let Some(end) = end else {
                            return Ok(());
                        };
                        self.in_line = InLine::No;
                        self.line_start = true;
                        position = end + 1;
                        continue;
                    }
                    if self.line_start && matches!(chunk[position], b'>' | b';') {
                        if chunk[position] == b'>' {
                            self.close_record();
                            self.records += 1;
                            self.in_record = true;
                            self.length = 0;
                            self.name.clear();
                            self.in_line = InLine::Name;
                        } else {
                            self.in_line = InLine::Comment;
                        }
                        position += 1;
                        continue;
                    }
                    // Sequence up to the next line that starts a record or a comment.
                    let mut found = None;
                    let mut from = position;
                    while let Some(i) = memchr::memchr(b'\n', &chunk[from..]) {
                        let at = from + i;
                        if matches!(chunk.get(at + 1), Some(b'>' | b';')) {
                            found = Some(at);
                            break;
                        }
                        from = at + 1;
                    }
                    match found {
                        None => {
                            self.sequence(&chunk[position..])?;
                            self.line_start = chunk.ends_with(b"\n");
                            return Ok(());
                        }
                        Some(end) => {
                            self.sequence(&chunk[position..=end])?;
                            self.line_start = true;
                            position = end + 1;
                        }
                    }
                }
                Ok(())
            }

            /// The statistics, or the reference's failure without sequence.
            pub fn result(&mut self) -> Result<VitalStats, String> {
                self.close_record();
                if self.records == 0 {
                    return Err("the FASTA holds no '>' records".to_owned());
                }
                if self.scaffolds.is_empty() {
                    return Err("the FASTA records hold no bases".to_owned());
                }
                Ok(VitalStats {
                    total_base_pairs: self.scaffolds.iter().sum(),
                    number_contigs: self.contigs.len() as u64,
                    number_scaffolds: self.scaffolds.len() as u64,
                    contig_nx: (!self.contigs.is_empty()).then(|| nx_lx(&self.contigs)),
                    scaffold_nx: nx_lx(&self.scaffolds),
                    gc_hundredths: (self.acgt > 0).then(|| gc_hundredths(self.gc, self.acgt)),
                })
            }

            /// The reference's warning about records without bases, if any.
            pub fn warnings(&self) -> Vec<String> {
                if self.empty_records == 0 {
                    return Vec::new();
                }
                let more = self.empty_records - self.empty_names.len() as u64;
                let mut names = self.empty_names.join(", ");
                if more > 0 {
                    names.push_str(&format!(" and {more} more"));
                }
                vec![format!(
                    "{} record(s) without bases are not counted as scaffolds: {names}",
                    self.empty_records
                )]
            }
        }
    }

    /// xorshift64*.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// FASTA-like text from pieces that exercise every branch: records,
    /// comments, CR, LF and CRLF, other whitespace, N gaps, every IUPAC
    /// code in both cases, strays (ASCII, Latin-1, control), compression
    /// magics, long and non-UTF-8 names, empty records.
    fn shaped(rng: &mut Rng) -> Vec<u8> {
        const PIECES: &[&[u8]] = &[
            b">",
            b">r1 x",
            b">\xff\xfename",
            b";c",
            b";",
            b"\n",
            b"\r",
            b"\r\n",
            b" ",
            b"\t",
            b"\x0b",
            b"\x0c",
            b"ACGT",
            b"acgtu",
            b"NNNN",
            b"n",
            b"RYSWKMBDHV",
            b"rysw",
            b"GGCC",
            b"\n>",
            b"\n;",
            b"\r>",
            b"\r\n>",
            b"\n>e\n",
            b"\n>\n",
        ];
        const STRAYS: &[&[u8]] = &[
            b"X",
            b"\xe9",
            b"\x01",
            b"-",
            b"*",
            b"BZh",
            b"\xfd7zXZ\x00",
            b"\x28\xb5\x2f\xfd",
        ];
        let mut out = Vec::new();
        if rng.below(4) != 0 {
            out.extend_from_slice(b">s\n");
        }
        let strays = rng.below(3) == 0;
        for _ in 0..rng.below(60) {
            match rng.below(80) {
                0 => out.extend(std::iter::repeat_n(b'A', 300 + rng.below(300))),
                1 => {
                    out.push(b'>');
                    out.extend(std::iter::repeat_n(b'w', 200 + rng.below(400)));
                }
                2..=4 if strays => out.extend_from_slice(STRAYS[rng.below(STRAYS.len())]),
                _ => out.extend_from_slice(PIECES[rng.below(PIECES.len())]),
            }
        }
        out
    }

    fn split<'a>(rng: &mut Rng, data: &'a [u8]) -> Vec<&'a [u8]> {
        let mut pieces = Vec::new();
        let mut rest = data;
        while !rest.is_empty() {
            let n = match rng.below(4) {
                0 => 0,
                1 => 1,
                2 => rng.below(8),
                _ => rng.below(rest.len() + 1),
            }
            .min(rest.len());
            pieces.push(&rest[..n]);
            rest = &rest[n..];
        }
        pieces
    }

    type Outcome = (Result<VitalStats, String>, Vec<String>);

    fn run_new(pieces: &[&[u8]]) -> Outcome {
        let mut stats = FastaStats::new();
        for piece in pieces {
            if let Err(e) = stats.feed(piece) {
                return (Err(e), Vec::new());
            }
        }
        let result = stats.result();
        (result, stats.warnings())
    }

    fn run_old(pieces: &[&[u8]]) -> Outcome {
        let mut stats = legacy::FastaStats::new();
        for piece in pieces {
            if let Err(e) = stats.feed(piece) {
                return (Err(e), Vec::new());
            }
        }
        let result = stats.result();
        (result, stats.warnings())
    }

    #[test]
    fn the_in_place_statistics_match_the_legacy_ones() {
        // 20,000 shaped inputs, each whole and at three random splits,
        // against the legacy computer fed the same pieces: every result,
        // error and warning the same. (Both judge a compression magic by
        // the first piece's start, so the split is the oracle's too; the
        // engine always feeds whole 1 MiB windows.)
        let mut rng = Rng(0x005e_ed0f_7a15);
        let (mut ok, mut failed) = (0, 0);
        for _ in 0..20_000 {
            let data = shaped(&mut rng);
            let want = run_old(&[&data]);
            match &want.0 {
                Ok(_) => ok += 1,
                Err(_) => failed += 1,
            }
            assert_eq!(
                run_new(&[&data]),
                want,
                "{:?}",
                String::from_utf8_lossy(&data)
            );
            for _ in 0..3 {
                let pieces = split(&mut rng, &data);
                assert_eq!(
                    run_new(&pieces),
                    run_old(&pieces),
                    "{:?}",
                    String::from_utf8_lossy(&data)
                );
            }
        }
        assert!(
            ok > 3_000 && failed > 3_000,
            "{ok} results, {failed} errors"
        );
    }

    #[test]
    fn nx_thresholds_are_exact() {
        assert_eq!(nx_lx(&[10, 10]), [10, 1, 10, 2]);
        assert_eq!(nx_lx(&[5, 3, 2]), [5, 1, 2, 3]);
    }
}
