// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! How much room a combine needs: estimates from the record and the text.

use super::*;

/// The room for checking `record` ([`room::SchemaRoom`]): for any record,
/// [`room::PER_CHECK_NODE`] a node; for one that fails its schema,
/// [`room::PER_SCHEMA_NODE`] more.
pub(crate) fn check_room(record: &Value) -> usize {
    let (nodes, text) = record_size(record);
    room::FIXED
        .saturating_add(nodes.saturating_mul(room::PER_CHECK_NODE))
        .saturating_add(text.saturating_mul(room::PER_CHECK_TEXT_BYTE))
        .saturating_add(escaped_room(record))
}

/// The room for what a message that quotes `record`'s texts escapes: each
/// byte a `repr` adds to a text ([`room::PER_ESCAPED_BYTE`]). Nothing for
/// a text that is quoted as it is, whose own bytes the caller charges.
pub(crate) fn escaped_room(record: &Value) -> usize {
    fn added(value: &Value) -> usize {
        let of = |items: &mut dyn Iterator<Item = usize>| items.fold(0, usize::saturating_add);
        match value {
            Value::String(s) => crate::yaml::escapes_len(s),
            Value::Array(items) => of(&mut items.iter().map(added)),
            Value::Object(entries) => of(&mut entries
                .iter()
                .map(|(key, v)| crate::yaml::escapes_len(key).saturating_add(added(v)))),
            Value::Number(_) | Value::Null | Value::Bool(_) => 0,
        }
    }
    added(record).saturating_mul(room::PER_ESCAPED_BYTE)
}

/// The room for checking a record against its schema when it fails it
/// ([`room::SchemaRoom`]), by the nodes the schema checks and the record's
/// text (`schema::validate_record` counts them).
pub(crate) fn schema_room(nodes: usize, text: usize) -> usize {
    room::FIXED
        .saturating_add(nodes.saturating_mul(room::PER_SCHEMA_NODE))
        .saturating_add(text.saturating_mul(room::PER_SCHEMA_TEXT_BYTE))
}

/// The nodes of `record`, counted as [`count_nodes`] counts them, and its
/// text (strings, keys and the digits numbers are written out with).
/// Counted by recursion (no allocation; the depth is bounded by
/// `yaml_depth`, as the parser's own).
pub(crate) fn record_size(record: &Value) -> (usize, usize) {
    fn count(value: &Value, nodes: &mut usize, text: &mut usize) {
        *nodes = nodes.saturating_add(1);
        match value {
            Value::String(s) => *text = text.saturating_add(s.len()),
            Value::Number(n) => {
                // The mantissa too: nothing else charges its digits.
                *text = text.saturating_add(n.text_bytes_bound().saturating_add(32));
            }
            Value::Array(items) => items.iter().for_each(|v| count(v, nodes, text)),
            Value::Object(entries) => {
                for (key, v) in entries {
                    *nodes = nodes.saturating_add(1);
                    *text = text.saturating_add(key.len());
                    count(v, nodes, text);
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }
    let (mut nodes, mut text) = (0usize, 0usize);
    count(record, &mut nodes, &mut text);
    (nodes, text)
}

/// The number of YAML nodes in `value` (each scalar, sequence and mapping,
/// and each mapping key), and the zeros its numbers' exponents expand to
/// ([`room::PER_EXPONENT_DIGIT`]; the callers charge the mantissas with the
/// header's or the metadata's bytes).
pub(super) fn count_nodes(value: &Value) -> (usize, usize) {
    let mut count = 0usize;
    let mut expansion = 0usize;
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        count += 1;
        match v {
            Value::Number(n) => expansion = expansion.saturating_add(n.canonical_zeros()),
            Value::Array(items) => stack.extend(items.iter()),
            Value::Object(entries) => {
                count += entries.len();
                stack.extend(entries.iter().map(|(_, v)| v));
            }
            _ => {}
        }
    }
    (count, expansion)
}

/// An upper estimate of the YAML nodes in `text`, without parsing: each
/// node but the first is introduced by a line break, `,`, `:`, `-`, `?`,
/// `[` or `{` (a mapping key and its value by one `:`), so at most twice
/// their count plus two. An alias can repeat a subtree, so text with one
/// is charged `limit`: an alias is a `*` and an anchor a `&` where a token
/// starts (at the text's or a line's start, or after a blank, `,`, `:`,
/// `[`, `{`, `-` or `?`) followed by a name character, and text is charged
/// only when it has both (review of #315: a `*` in a description, such as
/// `*E. coli*`, charged a small header the whole limit).
///
/// Also the digits its numbers' exponents expand to ([`NodeCount`]).
pub(super) fn text_estimate(text: &[u8], limit: usize) -> (usize, usize) {
    let mut count = NodeCount::default();
    count.feed(text);
    (count.estimate(limit), count.expansion(limit))
}

/// The room for reading metadata `text` whole, and holding its record.
pub(super) fn metadata_text_room(text: &[u8], node_limit: usize) -> usize {
    let (nodes, expansion) = text_estimate(text, node_limit);
    room::FIXED
        .saturating_add(text.len().saturating_mul(room::PER_METADATA_BYTE))
        .saturating_add(nodes.saturating_mul(room::PER_NODE))
        .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
}

/// [`metadata_text_room`] for the YAML reader.
pub(crate) fn text_room(text: &str, node_limit: u64) -> usize {
    metadata_text_room(
        text.as_bytes(),
        usize::try_from(node_limit).unwrap_or(usize::MAX),
    )
}

/// [`text_estimate`] over text that arrives in pieces (an inflating pass),
/// and the expansion of exponent numbers: a number written with an
/// exponent (`1.5e300`) is held in exact positional notation while the
/// record is checked against the schema (up to 1,000 digits), so it is
/// charged for those digits ([`room::PER_EXPONENT_DIGIT`] each), however
/// short its text (review of #305).
///
/// Only a whole token that reads as a number counts (YAML 1.2 core and
/// JSON: `[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)[eE][-+]?[0-9]+`, so `1.e+300`
/// too; review of #308), and only where a value can start: at the text's
/// or a line's start or after `:`, `,`, `[`, `{`, `-` or `?` (blanks
/// between). So text in a quoted scalar or a comment (`"1e999x"`,
/// `# 1e999 1e999`) and tokens such as `1e999x` or `0x1e5` cost nothing,
/// with no quote tracking that a stray quote could throw off. The number
/// is normalized (its fraction's length taken from the exponent, trailing
/// zeros stripped), which moves the exponent by at most the token's
/// mantissa digits. So a number is charged its written exponent's size
/// plus those digits, at most 1,000 (all `Number::canonical` writes out),
/// and costs nothing only when the written exponent is past 1,000 by more
/// than those digits: `10000e-1004`, held as `1e-1000`, is charged
/// (re-review of #308). Each number is a node, so the expansion is at most 1,000 digits
/// per node of [`NodeCount::estimate`].
#[derive(Default)]
pub(super) struct NodeCount {
    delimiters: usize,
    /// Whether an anchor (`&name`) and an alias (`*name`) were seen where
    /// a token starts.
    anchor: bool,
    alias: bool,
    /// The byte before the current one, if any, and a `&` or `*` that
    /// started a token, until the next byte says whether a name follows.
    prev: Option<u8>,
    pending: Option<u8>,
    /// Digits that exponents expand to.
    expansion: usize,
    token: Token,
    /// The current token's mantissa digits (integer and fraction).
    mantissa: usize,
    /// The last byte other than a blank (space or tab), if any.
    last: Option<u8>,
}

/// Where the scan is in the current token.
#[derive(Default, Clone, Copy, PartialEq)]
enum Token {
    /// Between tokens.
    #[default]
    Between,
    /// A number so far: its sign, integer digits, point (after digits or
    /// alone), fraction digits, exponent marker, exponent sign, exponent
    /// value (saturating).
    Sign,
    Integer,
    Point,
    PointOnly,
    Fraction,
    Marker,
    ExponentSign,
    Exponent(usize),
    /// A token that is not a number, or not where a value starts.
    Other,
}

/// The most digits a number's exact text is written with (`Number::canonical`).
const CANONICAL_DIGITS: usize = 1000;

/// Bytes that end a token.
fn ends_token(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' | b'[' | b']' | b'{' | b'}'
    )
}

impl NodeCount {
    pub(super) fn feed(&mut self, text: &[u8]) {
        for &b in text {
            self.token = self.step(b);
            if !matches!(b, b' ' | b'\t') {
                self.last = Some(b);
            }
            match b {
                b'\n' | b'\r' | b',' | b':' | b'-' | b'?' | b'[' | b'{' => self.delimiters += 1,
                _ => {}
            }
            if let Some(sigil) = self.pending.take() {
                let name = !matches!(
                    b,
                    b' ' | b'\t' | b'\n' | b'\r' | b',' | b'[' | b']' | b'{' | b'}'
                );
                if name && sigil == b'&' {
                    self.anchor = true;
                } else if name {
                    self.alias = true;
                }
            }
            let token_start = matches!(
                self.prev,
                None | Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' | b'[' | b'{' | b'-' | b'?')
            );
            if token_start && matches!(b, b'&' | b'*') {
                self.pending = Some(b);
            }
            self.prev = Some(b);
        }
    }

    /// Whether the text has both an anchor and an alias.
    fn aliased(&self) -> bool {
        self.anchor && self.alias
    }

    /// The token state after `b`.
    fn step(&mut self, b: u8) -> Token {
        let digit = b.is_ascii_digit();
        if ends_token(b) {
            if let Token::Exponent(e) = self.token {
                self.charge(e);
            }
            self.mantissa = 0;
            return Token::Between;
        }
        let next = match (self.token, b) {
            (Token::Between, _)
                if !matches!(
                    self.last,
                    None | Some(b'\n' | b'\r' | b':' | b',' | b'[' | b'{' | b'-' | b'?')
                ) =>
            {
                Token::Other
            }
            (Token::Between, b'-' | b'+') => Token::Sign,
            (Token::Between | Token::Sign, b'.') => Token::PointOnly,
            (Token::Between | Token::Sign | Token::Integer, _) if digit => Token::Integer,
            (Token::Integer, b'.') => Token::Point,
            (Token::Point | Token::Fraction | Token::PointOnly, _) if digit => Token::Fraction,
            (Token::Integer | Token::Point | Token::Fraction, b'e' | b'E') => Token::Marker,
            (Token::Marker, b'-' | b'+') => Token::ExponentSign,
            (Token::Marker | Token::ExponentSign, _) if digit => {
                Token::Exponent(usize::from(b - b'0'))
            }
            (Token::Exponent(e), _) if digit => {
                Token::Exponent(e.saturating_mul(10).saturating_add(usize::from(b - b'0')))
            }
            _ => Token::Other,
        };
        if digit && matches!(next, Token::Integer | Token::Fraction) {
            self.mantissa = self.mantissa.saturating_add(1);
        }
        next
    }

    /// The digits a number with this written exponent may expand to.
    fn digits(&self, exponent: usize) -> usize {
        if exponent > CANONICAL_DIGITS.saturating_add(self.mantissa) {
            0
        } else {
            exponent.saturating_add(self.mantissa).min(CANONICAL_DIGITS)
        }
    }

    fn charge(&mut self, exponent: usize) {
        self.expansion = self.expansion.saturating_add(self.digits(exponent));
    }

    fn estimate(&self, limit: usize) -> usize {
        if self.aliased() {
            return limit;
        }
        self.delimiters
            .saturating_mul(2)
            .saturating_add(2)
            .min(limit)
    }

    /// The exponents' digits (the token the text may end in included), at
    /// most 1,000 per node of [`NodeCount::estimate`] up to `limit`.
    pub(super) fn expansion(&self, limit: usize) -> usize {
        let pending = match self.token {
            Token::Exponent(e) => self.digits(e),
            _ => 0,
        };
        self.expansion
            .saturating_add(pending)
            .min(self.estimate(limit).saturating_mul(CANONICAL_DIGITS))
    }
}

/// The size of gzip `input` decompressed, counted up to one byte past
/// `limit`, and the [`text_estimate`] and exponent expansion
/// ([`NodeCount`]) of the text up to `limit`, by an
/// inflating pass that keeps nothing (review of #305: the compressed bytes
/// say nothing of either). An invalid stream is counted to where it fails,
/// where reading it fails too.
/// Fails when the decoder's memory cannot be had (Tools#310).
pub(super) fn inflated_estimate(
    input: &[u8],
    limit: usize,
    node_limit: usize,
) -> Result<(usize, usize, usize), DecoderMemory> {
    let mut seen = 0usize;
    let mut count = NodeCount::default();
    let mut decoder = crate::gzip::Decoder::try_new()?;
    let _ = decoder.push(input, &mut |piece: &[u8]| {
        let within = piece.len().min(limit.saturating_sub(seen));
        count.feed(&piece[..within]);
        seen = seen.saturating_add(piece.len());
        if seen > limit {
            // Past the limit, reading stops: no need to inflate the rest.
            return Err(());
        }
        Ok(())
    });
    Ok((
        seen,
        count.estimate(node_limit),
        count.expansion(node_limit),
    ))
}

/// An upper estimate of the FHR header block in a plain sequence file,
/// without allocating: the prefixed lines in the framer's header phase, up
/// to `cap` bytes; their size, their [`text_estimate`] and their exponent
/// expansion ([`NodeCount`]). See [`HeaderScan`].
pub(super) fn header_estimate(
    kind: Kind,
    input: &[u8],
    cap: usize,
    node_limit: usize,
) -> (usize, usize, usize) {
    let mut scan = HeaderScan::new(kind, cap, node_limit, None);
    scan.feed(input);
    scan.finish()
}

/// [`header_estimate`] of a gzip sequence file, by an inflating pass that
/// keeps nothing and stops where the header phase ends, or past
/// [`INFLATED_SCAN_BOUND`] bytes of other lines in it. Fails when the
/// decoder's memory cannot be had (Tools#310).
pub(super) fn inflated_header_estimate(
    kind: Kind,
    input: &[u8],
    cap: usize,
    node_limit: usize,
) -> Result<(usize, usize, usize), DecoderMemory> {
    let mut scan = HeaderScan::new(kind, cap, node_limit, Some(INFLATED_SCAN_BOUND));
    let mut decoder = crate::gzip::Decoder::try_new()?;
    let _ = decoder.push(input, &mut |piece: &[u8]| {
        if scan.feed(piece) { Ok(()) } else { Err(()) }
    });
    Ok(scan.finish())
}

/// The scan of [`header_estimate`], fed in pieces. The phase ends as the
/// framer ends it: in FASTA at the first `>` line (any other line, a stray
/// first line included, keeps it open; review of #305), in GFA and GFF3 at
/// the first line that is neither a comment nor blank (GFF3's line 1
/// aside; a blank line is one of Python's whitespace bytes only, as the
/// framer judges it). Lines end at a CR or an LF.
///
/// An inflating pass stops after `bound` bytes of lines in the header phase
/// that are not header lines (comments, pragmas, a FASTA's stray lines,
/// which can go on without end), so that it does not decompress the rest
/// of a large file (review of #308). Then what is past it is unknown, and
/// both limits and the most exponent expansion are charged. A plain scan
/// keeps nothing and has no bound (re-review of #308: comments do not
/// raise its cost).
pub(super) struct HeaderScan {
    kind: Kind,
    cap: usize,
    node_limit: usize,
    total: usize,
    nodes: usize,
    expansion: usize,
    /// Lines ended so far.
    lines: usize,
    /// The current line's first bytes (up to the prefix's length).
    head: [u8; 2],
    head_len: usize,
    /// The current line's length so far.
    length: usize,
    /// Whether the current line holds anything but ASCII whitespace.
    text: bool,
    /// The current line's count, from after its prefix, when it is a
    /// header line.
    count: NodeCount,
    /// Whether a header line so far had an anchor, and one an alias: the
    /// header is one YAML text, so they may be on different lines.
    anchor: bool,
    alias: bool,
    done: bool,
    /// The most bytes of other lines to scan, the bytes of other lines
    /// scanned, and whether the scan stopped at the bound.
    bound: Option<usize>,
    other: usize,
    bounded: bool,
}

/// The bytes of lines other than header lines that an inflating header
/// scan reads in the header phase before it stops ([`HeaderScan`]).
const INFLATED_SCAN_BOUND: usize = 64 << 20;

impl HeaderScan {
    pub(super) fn new(
        kind: Kind,
        cap: usize,
        node_limit: usize,
        bound: Option<usize>,
    ) -> HeaderScan {
        HeaderScan {
            kind,
            cap,
            node_limit,
            total: 0,
            nodes: 0,
            expansion: 0,
            lines: 0,
            head: [0; 2],
            head_len: 0,
            length: 0,
            text: false,
            count: NodeCount::default(),
            anchor: false,
            alias: false,
            done: false,
            bound,
            other: 0,
            bounded: false,
        }
    }

    /// Whether the line so far starts with the prefix.
    fn is_header(&self) -> bool {
        self.head_len == 2 && self.head == *self.kind.prefix()
    }

    /// Feed `data`; false once the scan has ended.
    pub(super) fn feed(&mut self, data: &[u8]) -> bool {
        for &b in data {
            if self.done {
                return false;
            }
            if let Some(bound) = self.bound {
                // A line is counted as other until its prefix is seen.
                if !self.is_header() {
                    self.other += 1;
                    if self.other > bound {
                        self.bounded = true;
                        self.done = true;
                        return false;
                    }
                }
            }
            if self.head_len < 2 && b != b'\n' && b != b'\r' {
                self.head[self.head_len] = b;
                self.head_len += 1;
                if self.head_len == 1 && self.kind == Kind::Fasta && b == b'>' {
                    self.done = true;
                    return false;
                }
            } else if self.is_header() {
                self.count.feed(&[b]);
            }
            self.length += 1;
            self.text |= !crate::framing::is_py_space(b);
            if b == b'\n' || b == b'\r' {
                self.end_line();
            }
        }
        !self.done
    }

    fn end_line(&mut self) {
        if self.is_header() {
            self.anchor |= self.count.anchor;
            self.alias |= self.count.alias;
            self.total = self.total.saturating_add(self.length);
            self.nodes = self
                .nodes
                .saturating_add(self.count.estimate(self.node_limit));
            self.expansion = self
                .expansion
                .saturating_add(self.count.expansion(self.node_limit));
            if self.total >= self.cap {
                self.done = true;
            }
        } else if self.kind != Kind::Fasta
            && !(self.head_len > 0 && self.head[0] == self.kind.prefix()[0]
                || !self.text
                || (self.kind == Kind::Gff3 && self.lines == 0))
        {
            self.done = true;
        }
        self.lines += 1;
        self.head_len = 0;
        self.length = 0;
        self.text = false;
        self.count = NodeCount::default();
    }

    pub(super) fn finish(mut self) -> (usize, usize, usize) {
        if self.bounded {
            return (
                self.cap,
                self.node_limit,
                self.node_limit.saturating_mul(CANONICAL_DIGITS),
            );
        }
        if !self.done && self.length > 0 {
            self.end_line();
        }
        let nodes = if self.anchor && self.alias {
            self.node_limit
        } else {
            self.nodes.min(self.node_limit)
        };
        (
            self.total.min(self.cap),
            nodes,
            self.expansion.min(nodes.saturating_mul(CANONICAL_DIGITS)),
        )
    }
}

/// [`CombineError::OutOfMemory`] for a schema check whose room
/// ([`room::SchemaRoom`]) did not fit.
pub(crate) fn schema_out_of_memory(bytes: usize, what: &str) -> CombineError {
    CombineError::OutOfMemory(format!(
        "memory ran out reserving room to check {what} ({bytes} bytes); use a host with more \
         memory"
    ))
}

/// Reserve `bytes` and release them at once (see [`room`]).
pub(crate) fn reserve_room(bytes: usize, what: &str) -> Result<(), CombineError> {
    if !room::RESERVED {
        return Ok(());
    }
    let mut reserved = Vec::<u8>::new();
    if reserved.try_reserve_exact(bytes).is_err() {
        return Err(CombineError::OutOfMemory(format!(
            "memory ran out reserving room to {what} ({bytes} bytes); use a host with more memory"
        )));
    }
    crate::room_mark::reserved(bytes);
    Ok(())
}
