// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! PyYAML's reading of one flow collection.
//!
//! `saphyr-parser` reads flow collections by YAML 1.2, which accepts forms
//! PyYAML 6's scanner and parser refuse (a simple key over 1024 characters
//! or spanning a line, `|` or `>` starting a flow token, `?` after a flow
//! node, an empty implicit key such as `{: b}`) and reads some forms
//! PyYAML accepts as other values (`[?x]` is `[{x: null}]` to PyYAML and
//! `["?x"]` to YAML 1.2).
//!
//! This is a port of the flow-context part of PyYAML's `Scanner`
//! (`fetch_more_tokens`, the possible-simple-key bookkeeping,
//! `scan_flow_scalar`, `scan_plain`) and `Parser`
//! (`parse_flow_sequence_entry`, `parse_flow_mapping_key`, ...), run from a
//! `[` or `{` to its matching close. It gives PyYAML's events for the
//! collection, which the loader compares with `saphyr-parser`'s: the
//! loader refuses the collection where PyYAML raises or reads other
//! values.
//!
//! The scan stops at the first anchor, alias or tag: the reference refuses
//! every one (FORMAT.md R8, R12) when it composes that node. The events
//! before it are compared, and `saphyr-parser`'s next event must be one the
//! loader refuses for its anchor, alias or tag.
//!
//! The whole collection is scanned and parsed before its first node is
//! read, so its tokens grow with every item, past `yaml_nodes` too (the
//! loader's node limit, which fails the load at the first node past it).
//! Only the events of the nodes within the limit are ever compared, so the
//! check keeps the scalars' values and the events for those nodes only
//! (`budget`); past it a scalar token keeps no value and the events stop
//! ([`FlowRead::truncated`]), while the scan and parse go on to the
//! collection's end for the refusals; a scalar past it is scanned without
//! building its text. With `fallible` (in Wasm, while the call's room is
//! armed) everything the check allocates grows fallibly (the tokens, the
//! events, each scalar's text and the pieces it is built from, the copies
//! the events keep), and running out is [`FlowError::OutOfMemory`], which
//! the call reports as its out-of-memory error (Tools#336); otherwise they
//! grow as any table does. Within the budget the allocations are the same
//! as without it (the same sizes, in the same order), so a read that fits
//! does not move in memory.

use crate::room_mark::TryGrow;
use std::collections::HashMap;

/// PyYAML's white space and line breaks, plus the end of the text (`\0`).
const BLANK_OR_END: &[char] = &[
    '\0', ' ', '\t', '\r', '\n', '\u{85}', '\u{2028}', '\u{2029}',
];
const BREAKS: &[char] = &['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'];

/// PyYAML's `ESCAPE_REPLACEMENTS`.
fn escape_replacement(c: char) -> Option<char> {
    Some(match c {
        '0' => '\0',
        'a' => '\x07',
        'b' => '\x08',
        't' | '\t' => '\t',
        'n' => '\n',
        'v' => '\x0b',
        'f' => '\x0c',
        'r' => '\r',
        'e' => '\x1b',
        ' ' => ' ',
        '"' => '"',
        '\\' => '\\',
        '/' => '/',
        'N' => '\u{85}',
        '_' => '\u{a0}',
        'L' => '\u{2028}',
        'P' => '\u{2029}',
        _ => return None,
    })
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Token {
    SequenceStart,
    SequenceEnd,
    MappingStart,
    MappingEnd,
    Entry,
    Key,
    Value,
    /// The value, and whether it is plain.
    Scalar(String, bool),
    /// An anchor, alias or tag, where the scan stopped.
    Property,
}

/// One PyYAML parser event of the collection.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum FlowEvent {
    SequenceStart,
    MappingStart,
    End,
    /// The value, and whether it is plain (an empty node is plain `""`).
    Scalar(String, bool),
}

impl FlowEvent {
    /// Whether `self` (PyYAML's) is the event `other` (`saphyr-parser`'s):
    /// an empty node is a plain `~` there.
    pub(crate) fn same(&self, other: &FlowEvent) -> bool {
        match (self, other) {
            (FlowEvent::Scalar(a, true), FlowEvent::Scalar(b, true)) => {
                a == b || (a.is_empty() && b == "~")
            }
            _ => self == other,
        }
    }
}

struct SimpleKey {
    token_number: usize,
    index: usize,
    line: usize,
}

struct Scanner<'a> {
    chars: &'a [char],
    index: usize,
    line: usize,
    column: usize,
    flow_level: usize,
    allow_simple_key: bool,
    possible: HashMap<usize, SimpleKey>,
    tokens: Vec<Token>,
    /// How many more scalar tokens keep their values (the budget: each
    /// scalar token gives one node event, in token order, so the k-th one's
    /// is at least the k-th node event, and every scalar event within the
    /// budget comes from one of the first `budget` scalar tokens; the
    /// parser compares no scalar token's value).
    values_left: usize,
    /// Whether the tokens and the scalars' text grow fallibly.
    fallible: bool,
    /// Whether the scalar being scanned keeps its text (it is within the
    /// budget: `values_left` is not 0); otherwise its text is not built.
    keep: bool,
    /// The scan stopped past [`MAX_FLOW_DEPTH`].
    deep: bool,
}

/// PyYAML raises in the collection (at or before this char index), or
/// reads a value this check does not model (a lone surrogate escape).
pub(crate) struct Refused(pub(crate) usize);

/// Why the check gave no reading.
pub(crate) enum FlowError {
    /// PyYAML raises ([`Refused`]).
    Refused(Refused),
    /// A table could not grow by about this many bytes (only with
    /// `fallible`).
    OutOfMemory(usize),
}

type Scan<T> = Result<T, Halt>;

/// Why the scan or the parse ended early.
enum Halt {
    Refused(Refused),
    /// It reached the anchor, alias or tag the scan stopped at.
    Property,
    /// It nested deeper than [`MAX_FLOW_DEPTH`].
    Deep,
    /// A table could not grow (about this many bytes).
    OutOfMemory(usize),
}

/// Test-only: refuse the n-th fallible growth on the test's thread, as when
/// memory runs out (the crate forbids the unsafe code a refusing allocator
/// needs; the Wasm hosts' memory sweeps run out for real). Never set
/// outside tests.
#[cfg(test)]
pub(crate) mod refuse {
    use std::cell::Cell;

    thread_local! {
        /// (the growth to refuse from now, 0 for none; how many were made).
        static NTH: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }

    /// Whether this fallible growth is refused (counted either way).
    pub(crate) fn growth() -> bool {
        NTH.with(|n| {
            let (nth, seen) = n.get();
            n.set((nth, seen + 1));
            nth == seen + 1
        })
    }

    /// `f` with its `nth` fallible growth refused (0: none), and how many
    /// it made.
    pub(crate) fn refusing<T>(nth: usize, f: impl FnOnce() -> T) -> (T, usize) {
        NTH.with(|n| n.set((nth, 0)));
        let out = f();
        let (_, seen) = NTH.with(|n| n.replace((0, 0)));
        (out, seen)
    }
}

#[cfg(not(test))]
pub(crate) mod refuse {
    #[inline(always)]
    pub(crate) fn growth() -> bool {
        false
    }
}

/// Make room in `items` for one more, fallibly with `fallible`: the growth
/// `push` or `insert` would make (amortized doubling), so the table's
/// allocations are unchanged; [`Halt::OutOfMemory`] with about the bytes
/// asked for when it fails.
fn grow<T>(items: &mut Vec<T>, fallible: bool) -> Result<(), Halt> {
    if !fallible || items.len() < items.capacity() {
        return Ok(());
    }
    if !refuse::growth() && items.try_grow(1).is_ok() {
        return Ok(());
    }
    let wanted = items.capacity().saturating_mul(2).max(4);
    Err(Halt::OutOfMemory(
        wanted.saturating_mul(std::mem::size_of::<T>()),
    ))
}

/// Make room in `out` for `more` bytes, fallibly with `fallible`: the
/// growth `push_str`, `push` or `extend` makes there (amortized doubling),
/// so the string's allocations are unchanged.
fn room_for(out: &mut String, more: usize, fallible: bool) -> Result<(), Halt> {
    if !fallible || out.capacity() - out.len() >= more {
        return Ok(());
    }
    if !refuse::growth() && out.try_grow(more).is_ok() {
        return Ok(());
    }
    Err(Halt::OutOfMemory(out.len().saturating_add(more)))
}

/// Append `text` to `out` (fallibly with `fallible`).
fn put(out: &mut String, text: &str, fallible: bool) -> Result<(), Halt> {
    room_for(out, text.len(), fallible)?;
    out.push_str(text);
    Ok(())
}

/// Append `c` to `out` (fallibly with `fallible`).
fn put_char(out: &mut String, c: char, fallible: bool) -> Result<(), Halt> {
    room_for(out, c.len_utf8(), fallible)?;
    out.push(c);
    Ok(())
}

/// A copy of `value` (fallibly with `fallible`), as `clone` makes it: one
/// allocation of exactly its length.
fn copy(value: &str, fallible: bool) -> Result<String, Halt> {
    if !fallible {
        return Ok(value.to_owned());
    }
    let mut out = String::new();
    if !value.is_empty() && (refuse::growth() || out.try_grow_exact(value.len()).is_err()) {
        return Err(Halt::OutOfMemory(value.len()));
    }
    out.push_str(value);
    Ok(out)
}

/// How deep this check follows nested flow collections. The parser recurses;
/// past this depth the collection is left unchecked (`FlowRead::checked`),
/// which the reader refuses (inexactly). The YAML 1.2 scanner refuses more
/// than 255 flow levels anyway ("recursion limit exceeded"), and PyYAML's
/// composer, which recurses too, fails with a `RecursionError`.
const MAX_FLOW_DEPTH: usize = 256;

impl From<Refused> for Halt {
    fn from(refused: Refused) -> Halt {
        Halt::Refused(refused)
    }
}

/// PyYAML's reading of a flow collection.
pub(crate) struct FlowRead {
    /// Whether the collection was checked: false past [`MAX_FLOW_DEPTH`],
    /// where `events` is empty and `stopped` false.
    pub(crate) checked: bool,
    /// PyYAML's events, up to an anchor, alias or tag where `stopped`, and
    /// up to the first node past the budget where `truncated`.
    pub(crate) events: Vec<FlowEvent>,
    /// Whether the events stop at the first node past the budget (the
    /// loader fails that node at the node limit before comparing it).
    pub(crate) truncated: bool,
    /// The char index just past the collection's close (or the stop).
    pub(crate) end: usize,
    /// Whether the parse reached an anchor, alias or tag.
    pub(crate) stopped: bool,
}

impl Scanner<'_> {
    fn peek(&self, k: usize) -> char {
        self.chars.get(self.index + k).copied().unwrap_or('\0')
    }

    fn refuse<T>(&self) -> Scan<T> {
        Err(Refused(self.index + 1).into())
    }

    /// Append `token` (fallibly with `fallible`).
    fn push(&mut self, token: Token) -> Scan<()> {
        grow(&mut self.tokens, self.fallible)?;
        self.tokens.push(token);
        Ok(())
    }

    /// Append a scalar token of `value`, which it keeps within the budget.
    fn push_scalar(&mut self, value: String, plain: bool) -> Scan<()> {
        let value = if self.values_left > 0 {
            self.values_left -= 1;
            value
        } else {
            String::new()
        };
        self.push(Token::Scalar(value, plain))
    }

    fn prefix_is(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(k, c)| self.peek(k) == c)
    }

    /// The next `n` chars, read past (fallibly with `fallible`, with the
    /// allocations `collect` makes: room for `n` bytes, then each char's).
    fn take(&mut self, n: usize) -> Scan<String> {
        let chars = &self.chars[self.index..self.index + n];
        let text = if self.fallible {
            let mut text = String::new();
            room_for(&mut text, n, true)?;
            for &c in chars {
                put_char(&mut text, c, true)?;
            }
            text
        } else {
            chars.iter().collect()
        };
        self.forward(n);
        Ok(text)
    }

    /// The next `n` chars of the scalar being scanned, read past: built
    /// only if it keeps its text ([`Scanner::keep`]).
    fn take_text(&mut self, n: usize) -> Scan<String> {
        if self.keep {
            self.take(n)
        } else {
            self.forward(n);
            Ok(String::new())
        }
    }

    /// Append `text` to the scalar being scanned, if it keeps its text.
    fn put_text(&self, out: &mut String, text: &str) -> Scan<()> {
        if self.keep {
            put(out, text, self.fallible)?;
        }
        Ok(())
    }

    /// Append `c` to the scalar being scanned, if it keeps its text.
    fn put_text_char(&self, out: &mut String, c: char) -> Scan<()> {
        if self.keep {
            put_char(out, c, self.fallible)?;
        }
        Ok(())
    }

    fn forward(&mut self, n: usize) {
        for _ in 0..n {
            let Some(&ch) = self.chars.get(self.index) else {
                return;
            };
            self.index += 1;
            if matches!(ch, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
                || (ch == '\r' && self.peek(0) != '\n')
            {
                self.line += 1;
                self.column = 0;
            } else if ch != '\u{feff}' {
                self.column += 1;
            }
        }
    }

    /// `scan_line_break`: the break read, as PyYAML normalises it.
    fn line_break(&mut self) -> char {
        let ch = self.peek(0);
        if ch == '\r' && self.peek(1) == '\n' {
            self.forward(2);
            '\n'
        } else if matches!(ch, '\r' | '\n' | '\u{85}') {
            self.forward(1);
            '\n'
        } else if matches!(ch, '\u{2028}' | '\u{2029}') {
            self.forward(1);
            ch
        } else {
            '\0'
        }
    }

    fn document_separator(&self) -> bool {
        (self.prefix_is("---") || self.prefix_is("...")) && BLANK_OR_END.contains(&self.peek(3))
    }

    fn skip_to_next_token(&mut self) {
        if self.index == 0 && self.peek(0) == '\u{feff}' {
            self.forward(1);
        }
        loop {
            while self.peek(0) == ' ' {
                self.forward(1);
            }
            if self.peek(0) == '#' {
                while !matches!(
                    self.peek(0),
                    '\0' | '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}'
                ) {
                    self.forward(1);
                }
            }
            if BREAKS.contains(&self.peek(0)) {
                self.line_break();
            } else {
                return;
            }
        }
    }

    fn stale_keys(&mut self) {
        let (line, index) = (self.line, self.index);
        // Never required in the flow context, so a stale key is dropped.
        self.possible
            .retain(|_, key| key.line == line && index - key.index <= 1024);
    }

    /// Note a possible simple key at this flow level (fallibly with
    /// `fallible`: the table grows as `insert` grows it, by `reserve(1)`
    /// when it is full, so its allocations are unchanged).
    fn save_key(&mut self) -> Scan<()> {
        if self.allow_simple_key {
            if self.fallible
                && self.possible.len() == self.possible.capacity()
                && (refuse::growth() || self.possible.try_reserve(1).is_err())
            {
                let wanted = self.possible.capacity().saturating_mul(2).max(4);
                return Err(Halt::OutOfMemory(
                    wanted.saturating_mul(std::mem::size_of::<(usize, SimpleKey)>() + 1),
                ));
            }
            self.possible.insert(
                self.flow_level,
                SimpleKey {
                    token_number: self.tokens.len(),
                    index: self.index,
                    line: self.line,
                },
            );
        }
        Ok(())
    }

    fn remove_key(&mut self) {
        self.possible.remove(&self.flow_level);
    }

    /// Fetch one token (`fetch_more_tokens`); false once the collection
    /// this scan started at has closed, or at an anchor, alias or tag.
    fn fetch(&mut self) -> Scan<bool> {
        self.skip_to_next_token();
        self.stale_keys();
        let ch = self.peek(0);
        match ch {
            '\0' => return self.refuse(),
            '%' if self.column == 0 => return self.refuse(),
            '-' | '.' if self.column == 0 && self.document_separator() => return self.refuse(),
            '[' | '{' => {
                if self.flow_level >= MAX_FLOW_DEPTH {
                    self.deep = true;
                    return Ok(false);
                }
                self.save_key()?;
                self.flow_level += 1;
                self.allow_simple_key = true;
                self.forward(1);
                self.push(if ch == '[' {
                    Token::SequenceStart
                } else {
                    Token::MappingStart
                })?;
            }
            ']' | '}' => {
                self.remove_key();
                self.flow_level -= 1;
                self.allow_simple_key = false;
                self.forward(1);
                self.push(if ch == ']' {
                    Token::SequenceEnd
                } else {
                    Token::MappingEnd
                })?;
                return Ok(self.flow_level > 0);
            }
            ',' => {
                self.allow_simple_key = true;
                self.remove_key();
                self.forward(1);
                self.push(Token::Entry)?;
            }
            // A block entry in the flow context: the parser refuses it.
            '-' if BLANK_OR_END.contains(&self.peek(1)) => return self.refuse(),
            '?' => {
                self.allow_simple_key = false;
                self.remove_key();
                self.forward(1);
                self.push(Token::Key)?;
            }
            ':' => {
                if let Some(key) = self.possible.remove(&self.flow_level) {
                    grow(&mut self.tokens, self.fallible)?;
                    self.tokens.insert(key.token_number, Token::Key);
                }
                self.allow_simple_key = false;
                self.remove_key();
                self.forward(1);
                self.push(Token::Value)?;
            }
            '*' | '&' | '!' => {
                self.push(Token::Property)?;
                return Ok(false);
            }
            '\'' | '"' => {
                self.save_key()?;
                self.allow_simple_key = false;
                self.keep = self.values_left > 0;
                let value = self.flow_scalar(ch == '"')?;
                self.push_scalar(value, false)?;
            }
            _ if self.check_plain() => {
                self.save_key()?;
                self.allow_simple_key = false;
                self.keep = self.values_left > 0;
                let value = self.plain()?;
                self.push_scalar(value, true)?;
            }
            _ => return self.refuse(),
        }
        Ok(true)
    }

    fn check_plain(&self) -> bool {
        let ch = self.peek(0);
        !"\0 \t\r\n\u{85}\u{2028}\u{2029}-?:,[]{}#&*!|>'\"%@`".contains(ch)
            || (!BLANK_OR_END.contains(&self.peek(1)) && ch == '-')
    }

    /// The line breaks after a first one, folded as PyYAML folds them,
    /// appended to `out` (the scalar's text if `keep`, else a piece whose
    /// emptiness counts, always built).
    fn fold(&self, out: &mut String, first: char, breaks: &str, keep: bool) -> Scan<()> {
        if !keep {
            return Ok(());
        }
        if first != '\n' {
            put_char(out, first, self.fallible)?;
        } else if breaks.is_empty() {
            put_char(out, ' ', self.fallible)?;
        }
        put(out, breaks, self.fallible)
    }

    fn flow_scalar(&mut self, double: bool) -> Scan<String> {
        let quote = self.peek(0);
        self.forward(1);
        let mut out = String::new();
        self.flow_scalar_non_spaces(double, &mut out)?;
        while self.peek(0) != quote {
            self.flow_scalar_spaces(&mut out)?;
            self.flow_scalar_non_spaces(double, &mut out)?;
        }
        self.forward(1);
        Ok(out)
    }

    fn flow_scalar_non_spaces(&mut self, double: bool, out: &mut String) -> Scan<()> {
        loop {
            let mut length = 0;
            while !"'\"\\\0 \t\r\n\u{85}\u{2028}\u{2029}".contains(self.peek(length)) {
                length += 1;
            }
            let text = self.take_text(length)?;
            self.put_text(out, &text)?;
            let ch = self.peek(0);
            if !double && ch == '\'' && self.peek(1) == '\'' {
                self.put_text_char(out, '\'')?;
                self.forward(2);
            } else if (double && ch == '\'') || (!double && (ch == '"' || ch == '\\')) {
                self.put_text_char(out, ch)?;
                self.forward(1);
            } else if double && ch == '\\' {
                self.forward(1);
                let ch = self.peek(0);
                if let Some(replacement) = escape_replacement(ch) {
                    self.put_text_char(out, replacement)?;
                    self.forward(1);
                } else if let Some(length) = match ch {
                    'x' => Some(2),
                    'u' => Some(4),
                    'U' => Some(8),
                    _ => None,
                } {
                    self.forward(1);
                    let mut code: u32 = 0;
                    for k in 0..length {
                        let Some(digit) = self.peek(k).to_digit(16) else {
                            return Err(Refused(self.index + k + 1).into());
                        };
                        code = code * 16 + digit;
                    }
                    // `chr` past U+10FFFF raises; a lone surrogate is a
                    // value this check does not model.
                    let Some(c) = char::from_u32(code) else {
                        return self.refuse();
                    };
                    self.put_text_char(out, c)?;
                    self.forward(length);
                } else if BREAKS.contains(&ch) {
                    self.line_break();
                    let breaks = self.flow_scalar_breaks()?;
                    self.put_text(out, &breaks)?;
                } else {
                    return self.refuse();
                }
            } else {
                return Ok(());
            }
        }
    }

    fn flow_scalar_spaces(&mut self, out: &mut String) -> Scan<()> {
        let mut length = 0;
        while matches!(self.peek(length), ' ' | '\t') {
            length += 1;
        }
        let whitespace = self.take_text(length)?;
        let ch = self.peek(0);
        if ch == '\0' {
            return self.refuse();
        }
        if BREAKS.contains(&ch) {
            let first = self.line_break();
            let breaks = self.flow_scalar_breaks()?;
            self.fold(out, first, &breaks, self.keep)?;
        } else {
            self.put_text(out, &whitespace)?;
        }
        Ok(())
    }

    fn flow_scalar_breaks(&mut self) -> Scan<String> {
        let mut breaks = String::new();
        loop {
            if self.document_separator() {
                return self.refuse();
            }
            while matches!(self.peek(0), ' ' | '\t') {
                self.forward(1);
            }
            if BREAKS.contains(&self.peek(0)) {
                let c = self.line_break();
                self.put_text_char(&mut breaks, c)?;
            } else {
                return Ok(breaks);
            }
        }
    }

    /// `scan_plain` in the flow context, where indentation does not apply.
    fn plain(&mut self) -> Scan<String> {
        let mut out = String::new();
        let mut spaces = String::new();
        loop {
            if self.peek(0) == '#' {
                break;
            }
            let mut length = 0;
            loop {
                let ch = self.peek(length);
                if BLANK_OR_END.contains(&ch)
                    || (ch == ':' && {
                        let next = self.peek(length + 1);
                        BLANK_OR_END.contains(&next) || ",[]{}".contains(next)
                    })
                    || ",?[]{}".contains(ch)
                {
                    break;
                }
                length += 1;
            }
            if length == 0 {
                break;
            }
            self.allow_simple_key = false;
            self.put_text(&mut out, &spaces)?;
            let text = self.take_text(length)?;
            self.put_text(&mut out, &text)?;
            match self.plain_spaces()? {
                Some(next) if !next.is_empty() && self.peek(0) != '#' => spaces = next,
                _ => break,
            }
        }
        Ok(out)
    }

    /// `scan_plain_spaces`: the folded white space, or None where a document
    /// separator follows a line break.
    ///
    /// Its emptiness decides whether the scalar goes on, so it is built
    /// whether or not the scalar keeps its text.
    fn plain_spaces(&mut self) -> Scan<Option<String>> {
        let mut length = 0;
        while self.peek(length) == ' ' {
            length += 1;
        }
        let whitespace = self.take(length)?;
        if !BREAKS.contains(&self.peek(0)) {
            return Ok(Some(whitespace));
        }
        let first = self.line_break();
        self.allow_simple_key = true;
        if self.document_separator() {
            return Ok(None);
        }
        let mut breaks = String::new();
        while self.peek(0) == ' ' || BREAKS.contains(&self.peek(0)) {
            if self.peek(0) == ' ' {
                self.forward(1);
            } else {
                let c = self.line_break();
                put_char(&mut breaks, c, self.fallible)?;
                if self.document_separator() {
                    return Ok(None);
                }
            }
        }
        let mut out = String::new();
        self.fold(&mut out, first, &breaks, true)?;
        Ok(Some(out))
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    /// Where the scan ended, past the error a parser refusal names.
    end: usize,
    events: Vec<FlowEvent>,
    /// How many more node events are kept (the budget).
    nodes_left: usize,
    /// Whether a node past the budget was reached: no more events are kept.
    truncated: bool,
    /// Whether `events` grows fallibly.
    fallible: bool,
    depth: usize,
}

impl Parser<'_> {
    fn is(&self, options: &[Token]) -> bool {
        self.tokens
            .get(self.at)
            .is_some_and(|t| options.contains(t))
    }

    fn refuse<T>(&self) -> Result<T, Halt> {
        Err(Halt::Refused(Refused(self.end)))
    }

    /// Keep the event `event()` (a node's unless an End; fallibly with
    /// `fallible`) while the budget lasts: the first node past it, and
    /// everything after, is not kept (nor made).
    fn event(
        &mut self,
        node: bool,
        event: impl FnOnce() -> Result<FlowEvent, Halt>,
    ) -> Result<(), Halt> {
        if self.truncated {
            return Ok(());
        }
        if node {
            if self.nodes_left == 0 {
                self.truncated = true;
                return Ok(());
            }
            self.nodes_left -= 1;
        }
        // Made before the table grows, as `push(event())` makes it, so the
        // allocations come in the same order (Tools#336).
        let event = event()?;
        grow(&mut self.events, self.fallible)?;
        self.events.push(event);
        Ok(())
    }

    fn empty(&mut self) -> Result<(), Halt> {
        self.event(true, || Ok(FlowEvent::Scalar(String::new(), true)))
    }

    fn node(&mut self) -> Result<(), Halt> {
        match self.tokens.get(self.at) {
            Some(Token::Scalar(value, plain)) => {
                let fallible = self.fallible;
                self.event(true, || {
                    Ok(FlowEvent::Scalar(copy(value, fallible)?, *plain))
                })?;
                self.at += 1;
                Ok(())
            }
            Some(Token::SequenceStart) => {
                self.event(true, || Ok(FlowEvent::SequenceStart))?;
                self.at += 1;
                self.nested(Token::SequenceEnd)
            }
            Some(Token::MappingStart) => {
                self.event(true, || Ok(FlowEvent::MappingStart))?;
                self.at += 1;
                self.nested(Token::MappingEnd)
            }
            Some(Token::Property) => Err(Halt::Property),
            _ => self.refuse(),
        }
    }

    fn nested(&mut self, end: Token) -> Result<(), Halt> {
        if self.depth >= MAX_FLOW_DEPTH {
            return Err(Halt::Deep);
        }
        self.depth += 1;
        let result = self.collection(end);
        self.depth -= 1;
        result
    }

    /// `parse_flow_sequence_entry` (with its single-pair mappings) or
    /// `parse_flow_mapping_key`/`_value`, after the start token.
    fn collection(&mut self, end: Token) -> Result<(), Halt> {
        let in_sequence = end == Token::SequenceEnd;
        let mut first = true;
        loop {
            if self.is(std::slice::from_ref(&end)) {
                self.at += 1;
                self.event(false, || Ok(FlowEvent::End))?;
                return Ok(());
            }
            if !first {
                if !self.is(&[Token::Entry]) {
                    return self.refuse();
                }
                self.at += 1;
            }
            first = false;
            if self.is(&[Token::Key]) {
                self.at += 1;
                if in_sequence {
                    self.event(true, || Ok(FlowEvent::MappingStart))?;
                }
                if self.is(&[Token::Value, Token::Entry, end.clone()]) {
                    self.empty()?;
                } else {
                    self.node()?;
                }
                if self.is(&[Token::Value]) {
                    self.at += 1;
                    if self.is(&[Token::Entry, end.clone()]) {
                        self.empty()?;
                    } else {
                        self.node()?;
                    }
                } else {
                    self.empty()?;
                }
                if in_sequence {
                    self.event(false, || Ok(FlowEvent::End))?;
                }
            } else if !self.is(std::slice::from_ref(&end)) {
                self.node()?;
                if !in_sequence {
                    // A flow mapping entry without `?` or a simple key has
                    // an empty value: a `:` after it is refused.
                    self.empty()?;
                }
            }
        }
    }
}

/// PyYAML's reading of the flow collection whose `[` or `{` is at char
/// index `start` of `chars`, or `Refused` where PyYAML raises. Events are
/// kept for its first `budget` nodes (the collection's own included); with
/// `fallible`, its tables grow fallibly ([`FlowError::OutOfMemory`]).
pub(crate) fn pyyaml_flow(
    chars: &[char],
    start: usize,
    budget: usize,
    fallible: bool,
) -> Result<FlowRead, FlowError> {
    let mut column = 0;
    let mut i = start;
    while i > 0 && !BREAKS.contains(&chars[i - 1]) {
        if chars[i - 1] != '\u{feff}' {
            column += 1;
        }
        i -= 1;
    }
    let mut scanner = Scanner {
        chars,
        index: start,
        line: 0,
        column,
        flow_level: 0,
        allow_simple_key: true,
        possible: HashMap::new(),
        tokens: Vec::new(),
        values_left: budget,
        fallible,
        keep: true,
        deep: false,
    };
    loop {
        match scanner.fetch() {
            Ok(true) => {}
            Ok(false) => break,
            Err(Halt::Refused(refused)) => return Err(FlowError::Refused(refused)),
            Err(Halt::OutOfMemory(bytes)) => return Err(FlowError::OutOfMemory(bytes)),
            // The scan halts only where PyYAML raises or memory runs out.
            Err(Halt::Property | Halt::Deep) => unreachable!("the scan stops with Ok(false)"),
        }
    }
    let unchecked = FlowRead {
        checked: false,
        events: Vec::new(),
        truncated: false,
        end: scanner.index,
        stopped: false,
    };
    if scanner.deep {
        return Ok(unchecked);
    }
    let mut parser = Parser {
        tokens: &scanner.tokens,
        at: 0,
        end: scanner.index,
        events: Vec::new(),
        nodes_left: budget,
        truncated: false,
        fallible,
        depth: 0,
    };
    let stopped = match parser.node() {
        Ok(()) => false,
        Err(Halt::Property) => true,
        Err(Halt::Refused(refused)) => return Err(FlowError::Refused(refused)),
        Err(Halt::Deep) => return Ok(unchecked),
        Err(Halt::OutOfMemory(bytes)) => return Err(FlowError::OutOfMemory(bytes)),
    };
    if !stopped && parser.at != scanner.tokens.len() {
        return Err(FlowError::Refused(Refused(scanner.index)));
    }
    Ok(FlowRead {
        checked: true,
        truncated: parser.truncated,
        events: parser.events,
        end: scanner.index,
        stopped,
    })
}

#[cfg(test)]
mod tests {
    use super::refuse::refusing;
    use super::*;

    fn read(text: &str, budget: usize, fallible: bool) -> Result<FlowRead, FlowError> {
        let chars: Vec<char> = text.chars().collect();
        let start = chars.iter().position(|&c| c == '[' || c == '{').unwrap();
        pyyaml_flow(&chars, start, budget, fallible)
    }

    fn events(text: &str) -> Option<Vec<FlowEvent>> {
        let plain = read(text, usize::MAX, false).ok().map(|r| r.events);
        // Growing fallibly reads the same (memory suffices here).
        let fallible = read(text, usize::MAX, true).ok().map(|r| r.events);
        assert_eq!(fallible, plain, "{text:?}");
        plain
    }

    #[test]
    fn pyyaml_flow_acceptance() {
        // Each checked against PyYAML 6.0 (`yaml.safe_load`).
        for ok in [
            "x: [1, 2.5, {a: b}]",
            "x: {a: 1, b: [c, d]}",
            "x: [a: b, c]",
            "x: [? a : b]",
            "x: {? a : b}",
            "x: {a: }",
            "x: {a}",
            "x: [a,]",
            "x: [a:b]",
            "x: [-1, -a]",
            "x: ['a''b', \"c\\\"d\\x41\\u00e9\"]",
            "x: [a\n  b]",
            "x: ['a\n  b']",
            "x: [a # c\n  , b]",
            "x: [?x]",
            &format!("x: {{{}: 1}}", "a".repeat(1022)),
            // Stopped: the loader refuses the anchor, alias or tag itself.
            "x: [&a 1]",
            "x: [*a]",
            "x: [!!str a]",
        ] {
            assert!(events(ok).is_some(), "{ok:?}");
        }
        for refused in [
            &format!("x: {{{}: 1}}", "a".repeat(1025)),
            "x: [1, |.5]",
            "x: {a: |b}",
            "x: [1, >b]",
            "x: [1, 2? ]",
            "x: [1, 2?3]",
            "x: {a:?  b}",
            "x: {: b}",
            "x: [1, : 2.5]",
            "x: [1, 2.5, {a\n: b}]",
            "x: [- a]",
            "x: [a b: c: d]",
            "x: [a}",
            "x: [a",
            "x: [\"\\q\"]",
            "x: [\"\\U00110000\"]",
            "x: [a\n---\n]",
            "x: [@a]",
            "x: [`a]",
            "x: [a\tb]",
            // A parser error before the tag.
            "x: [15, {a: :!x b}]",
        ] {
            assert!(events(refused).is_none(), "{refused:?}");
        }
    }

    #[test]
    fn pyyaml_flow_values() {
        use FlowEvent::*;
        let s = |v: &str, plain| Scalar(v.to_owned(), plain);
        assert_eq!(
            events("x: [?x, a :b, 'c''d\n  e', \"f\\\n  g\", h\n\n  i]").unwrap(),
            vec![
                SequenceStart,
                MappingStart,
                s("x", true),
                s("", true),
                End,
                s("a :b", true),
                s("c'd e", false),
                s("fg", false),
                s("h\ni", true),
                End,
            ]
        );
        assert_eq!(
            events("x: {a, ? b, c: }").unwrap(),
            vec![
                MappingStart,
                s("a", true),
                s("", true),
                s("b", true),
                s("", true),
                s("c", true),
                s("", true),
                End,
            ]
        );
    }

    /// The events are kept for the first `budget` nodes, up to the first
    /// node past it (the Ends before it kept); the scan and parse still
    /// reach the end, so a refusal past the budget is still found.
    #[test]
    fn events_stop_at_the_first_node_past_the_budget() {
        let text = "x: [a, [b, {c: d}], [], e: f, g]";
        let all = read(text, usize::MAX, false).ok().unwrap();
        assert!(!all.truncated);
        let nodes = all.events.iter().filter(|e| **e != FlowEvent::End).count();
        assert_eq!(nodes, 12);
        for budget in 1..=nodes + 1 {
            let r = read(text, budget, false).ok().unwrap();
            assert_eq!(r.truncated, budget < nodes, "{budget}");
            assert_eq!(r.end, all.end);
            // A prefix of the events: up to (not including) the node past
            // the budget.
            let kept = all
                .events
                .iter()
                .scan(0, |n, e| {
                    if *e != FlowEvent::End {
                        *n += 1;
                    }
                    (*n <= budget).then_some(e)
                })
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(r.events, kept, "{budget}");
        }
        // Past the budget the collection is still read to its end.
        assert!(read("x: [a, b, c, |d]", 1, false).is_err());
        assert!(read("x: [a, b, c, d", 1, false).is_err());
        let stopped = read("x: [a, b, c, &d e]", 1, false).ok().unwrap();
        assert!(stopped.stopped && stopped.truncated);
    }

    /// Tools#336: growing fallibly, each table that cannot grow (the
    /// tokens, the key token inserted, the events) is `OutOfMemory`, never
    /// an abort, and the reading is unchanged once memory suffices.
    #[test]
    fn a_table_that_cannot_grow_is_out_of_memory() {
        let item = |i: usize| match i % 4 {
            0 => "1".to_owned(),
            1 => format!("'{}'", "q".repeat(i % 700)),
            2 => "{k: v}".to_owned(),
            _ => "[a, b: c]".to_owned(),
        };
        // Every scalar's text, its pieces and its event's copy grow
        // fallibly too, so each is refused in turn: few items, but every
        // form of scalar (quoted with escapes and folded breaks, plain over
        // lines).
        let items: Vec<String> = (0..600).map(item).collect();
        let text = format!(
            "x: [{}, \"e\\x41\\u00e9 \\\n  f\n\n g\", 'it''s', p q\n  r]",
            items.join(", ")
        );
        let chars: Vec<char> = text.chars().collect();
        let start = text.find('[').unwrap();
        for budget in [usize::MAX, 100] {
            let reference = pyyaml_flow(&chars, start, budget, false).ok().unwrap();
            let (_, tables) =
                refusing(0, || pyyaml_flow(&chars, start, budget, true).ok().unwrap());
            // The tokens and (most with the full budget) the events, each by
            // doubling, and the scalars' text.
            assert!(tables >= 2 * 7, "{tables} growths");
            // Not fallible: nothing is counted.
            let (_, none) = refusing(0, || {
                pyyaml_flow(&chars, start, budget, false).ok().unwrap()
            });
            assert_eq!(none, 0);
            for nth in 1..=tables + 1 {
                let (got, _) = refusing(nth, || pyyaml_flow(&chars, start, budget, true));
                match got {
                    Err(FlowError::OutOfMemory(bytes)) => {
                        assert!(nth <= tables);
                        assert!(bytes > 0, "{nth}");
                    }
                    Ok(read) => {
                        assert_eq!(nth, tables + 1);
                        assert_eq!(read.events, reference.events);
                        assert_eq!(read.truncated, reference.truncated);
                    }
                    Err(FlowError::Refused(_)) => panic!("{nth}: refused"),
                }
            }
        }
    }
    /// Tools#336 (review of #339): a scalar past the budget is scanned
    /// without building its text, however long; one within it is built
    /// (fallibly, with the growths it makes without `fallible`).
    #[test]
    fn a_scalar_past_the_budget_builds_no_text() {
        // The most any one growth asks for, each refused in turn.
        let largest = |budget: usize| {
            let long = "b".repeat(100_000);
            let text = format!("x: [a, {long}, \"{long}\", '{long}']");
            let chars: Vec<char> = text.chars().collect();
            let start = text.find('[').unwrap();
            let reference = pyyaml_flow(&chars, start, budget, false).ok().unwrap();
            let (read, made) =
                refusing(0, || pyyaml_flow(&chars, start, budget, true).ok().unwrap());
            assert_eq!(read.events, reference.events);
            (1..=made)
                .map(
                    |nth| match refusing(nth, || pyyaml_flow(&chars, start, budget, true)).0 {
                        Err(FlowError::OutOfMemory(bytes)) => bytes,
                        _ => panic!("{nth}: not out of memory"),
                    },
                )
                .max()
                .unwrap()
        };
        // Budget 1: the collection's event, and one scalar token's value
        // (`a`'s): the long scalars' text is never built.
        assert!(largest(1) < 100_000, "{}", largest(1));
        // Within it, it is built, fallibly.
        assert!(largest(usize::MAX) >= 100_000);
    }

    /// Tools#336 (review of #339): long scalars after many items and
    /// before them, each growth refused in turn: out of memory, never an
    /// abort, and with every growth made, the reading unchanged.
    #[test]
    fn long_scalars_that_cannot_grow_are_out_of_memory() {
        let long = format!("\"{}\"", "a".repeat(5_000));
        for text in [
            format!(
                "x: [{}{}]",
                "[],".repeat(2_000),
                [long.as_str(); 4].join(",")
            ),
            format!(
                "x: [{},{}[]]",
                [long.as_str(); 4].join(","),
                "[],".repeat(2_000)
            ),
        ] {
            let chars: Vec<char> = text.chars().collect();
            let start = text.find('[').unwrap();
            for budget in [usize::MAX, 1_000] {
                let reference = pyyaml_flow(&chars, start, budget, false).ok().unwrap();
                let (_, made) =
                    refusing(0, || pyyaml_flow(&chars, start, budget, true).ok().unwrap());
                for nth in 1..=made + 1 {
                    match refusing(nth, || pyyaml_flow(&chars, start, budget, true)).0 {
                        Err(FlowError::OutOfMemory(bytes)) => assert!(nth <= made && bytes > 0),
                        Ok(read) => {
                            assert_eq!(nth, made + 1);
                            assert_eq!(read.events, reference.events);
                        }
                        Err(FlowError::Refused(_)) => panic!("{nth}: refused"),
                    }
                }
            }
        }
    }
}
