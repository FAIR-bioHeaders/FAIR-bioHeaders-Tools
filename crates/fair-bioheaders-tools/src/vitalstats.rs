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
//! scaffolds only.
//!
//! Messages are the reference's without its `--stats-from: ` option prefix,
//! which is the host CLI's.

use crate::Container;
use crate::engine::Engine;
use crate::report::Diagnostic;
use crate::strip::StripError;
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
}

impl From<StripError> for VitalStatsError {
    fn from(error: StripError) -> VitalStatsError {
        match error {
            StripError::Framing { diagnostic, .. } => VitalStatsError::Framing(diagnostic),
            StripError::Engine(e) => VitalStatsError::Engine(e),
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

/// `100 * gc / acgt` in hundredths, halves rounded up, in integers.
pub fn gc_hundredths(gc: u64, acgt: u64) -> u64 {
    ((20000 * gc as u128 + acgt as u128) / (2 * acgt as u128)) as u64
}

/// `(N50, L50, N90, L90)` with exact integer thresholds.
pub fn nx_lx(lengths: &[u64]) -> [u64; 4] {
    let mut ordered = lengths.to_vec();
    ordered.sort_unstable_by(|a, b| b.cmp(a));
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
const REFERENCE_CHUNK: usize = 1 << 20;

/// A strip sink that holds one reference chunk's stripped bytes and feeds
/// them to the statistics when the strip stage flushes (the chunk framed
/// cleanly).
struct Sink<'a> {
    stats: &'a mut FastaStats,
    held: Vec<u8>,
    error: Option<String>,
}

impl Write for Sink<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.error.is_some() {
            return Err(std::io::Error::other("vitalStats failed"));
        }
        self.held.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.error.is_none() {
            if let Err(e) = self.stats.feed(&self.held) {
                self.error = Some(e);
            }
        }
        self.held.clear();
        if self.error.is_some() {
            return Err(std::io::Error::other("vitalStats failed"));
        }
        Ok(())
    }
}

impl Engine {
    /// `vitalStats` of a FASTA (its FHR header skipped, gzip/BGZF decoded),
    /// streamed; returns the statistics and the reference's warnings.
    pub fn vital_stats_reader<R: Read>(
        &self,
        reader: R,
    ) -> Result<(VitalStats, Vec<String>), VitalStatsError> {
        crate::engine::guard(|| {
            let mut stats = FastaStats::new();
            let mut sink = Sink {
                stats: &mut stats,
                held: Vec::new(),
                error: None,
            };
            let stripped = self.strip_reader_windows(
                Container::Fasta,
                reader,
                &mut sink,
                Some(REFERENCE_CHUNK),
            );
            if let Some(e) = sink.error.take() {
                return Err(VitalStatsError::Data(e));
            }
            stripped?;
            let result = stats.result().map_err(VitalStatsError::Data)?;
            Ok((result, stats.warnings()))
        })
    }

    /// [`Engine::vital_stats_reader`] over bytes.
    pub fn vital_stats_bytes(
        &self,
        input: &[u8],
    ) -> Result<(VitalStats, Vec<String>), VitalStatsError> {
        self.vital_stats_reader(input)
    }
}

impl From<crate::EngineError> for VitalStatsError {
    fn from(error: crate::EngineError) -> VitalStatsError {
        VitalStatsError::Engine(error)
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

    #[test]
    fn nx_thresholds_are_exact() {
        assert_eq!(nx_lx(&[10, 10]), [10, 1, 10, 2]);
        assert_eq!(nx_lx(&[5, 3, 2]), [5, 1, 2, 3]);
    }
}
