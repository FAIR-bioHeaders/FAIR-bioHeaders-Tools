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
    /// The scan stopped past [`MAX_FLOW_DEPTH`].
    deep: bool,
}

/// PyYAML raises in the collection (at or before this char index), or
/// reads a value this check does not model (a lone surrogate escape).
pub(crate) struct Refused(pub(crate) usize);

type Scan<T> = Result<T, Refused>;

/// Why the parse ended early.
enum Halt {
    Refused(Refused),
    /// It reached the anchor, alias or tag the scan stopped at.
    Property,
    /// It nested deeper than [`MAX_FLOW_DEPTH`].
    Deep,
}

/// How deep this check follows nested flow collections. The parser recurses;
/// past this depth the collection is left unchecked (`FlowRead::checked`).
/// The YAML 1.2 scanner refuses more than 255 flow levels ("recursion limit
/// exceeded") and the engine's depth limit is lower by default, as PyYAML's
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
    /// PyYAML's events, up to an anchor, alias or tag where `stopped`.
    pub(crate) events: Vec<FlowEvent>,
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
        Err(Refused(self.index + 1))
    }

    fn prefix_is(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(k, c)| self.peek(k) == c)
    }

    fn take(&mut self, n: usize) -> String {
        let text = self.chars[self.index..self.index + n].iter().collect();
        self.forward(n);
        text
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

    fn save_key(&mut self) {
        if self.allow_simple_key {
            self.possible.insert(
                self.flow_level,
                SimpleKey {
                    token_number: self.tokens.len(),
                    index: self.index,
                    line: self.line,
                },
            );
        }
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
                self.save_key();
                self.flow_level += 1;
                self.allow_simple_key = true;
                self.forward(1);
                self.tokens.push(if ch == '[' {
                    Token::SequenceStart
                } else {
                    Token::MappingStart
                });
            }
            ']' | '}' => {
                self.remove_key();
                self.flow_level -= 1;
                self.allow_simple_key = false;
                self.forward(1);
                self.tokens.push(if ch == ']' {
                    Token::SequenceEnd
                } else {
                    Token::MappingEnd
                });
                return Ok(self.flow_level > 0);
            }
            ',' => {
                self.allow_simple_key = true;
                self.remove_key();
                self.forward(1);
                self.tokens.push(Token::Entry);
            }
            // A block entry in the flow context: the parser refuses it.
            '-' if BLANK_OR_END.contains(&self.peek(1)) => return self.refuse(),
            '?' => {
                self.allow_simple_key = false;
                self.remove_key();
                self.forward(1);
                self.tokens.push(Token::Key);
            }
            ':' => {
                if let Some(key) = self.possible.remove(&self.flow_level) {
                    self.tokens.insert(key.token_number, Token::Key);
                }
                self.allow_simple_key = false;
                self.remove_key();
                self.forward(1);
                self.tokens.push(Token::Value);
            }
            '*' | '&' | '!' => {
                self.tokens.push(Token::Property);
                return Ok(false);
            }
            '\'' | '"' => {
                self.save_key();
                self.allow_simple_key = false;
                let value = self.flow_scalar(ch == '"')?;
                self.tokens.push(Token::Scalar(value, false));
            }
            _ if self.check_plain() => {
                self.save_key();
                self.allow_simple_key = false;
                let value = self.plain();
                self.tokens.push(Token::Scalar(value, true));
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

    /// The line breaks after a first one, folded as PyYAML folds them.
    fn fold(out: &mut String, first: char, breaks: &str) {
        if first != '\n' {
            out.push(first);
        } else if breaks.is_empty() {
            out.push(' ');
        }
        out.push_str(breaks);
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
            let text = self.take(length);
            out.push_str(&text);
            let ch = self.peek(0);
            if !double && ch == '\'' && self.peek(1) == '\'' {
                out.push('\'');
                self.forward(2);
            } else if (double && ch == '\'') || (!double && (ch == '"' || ch == '\\')) {
                out.push(ch);
                self.forward(1);
            } else if double && ch == '\\' {
                self.forward(1);
                let ch = self.peek(0);
                if let Some(replacement) = escape_replacement(ch) {
                    out.push(replacement);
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
                            return Err(Refused(self.index + k + 1));
                        };
                        code = code * 16 + digit;
                    }
                    // `chr` past U+10FFFF raises; a lone surrogate is a
                    // value this check does not model.
                    let Some(c) = char::from_u32(code) else {
                        return self.refuse();
                    };
                    out.push(c);
                    self.forward(length);
                } else if BREAKS.contains(&ch) {
                    self.line_break();
                    let breaks = self.flow_scalar_breaks()?;
                    out.push_str(&breaks);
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
        let whitespace = self.take(length);
        let ch = self.peek(0);
        if ch == '\0' {
            return self.refuse();
        }
        if BREAKS.contains(&ch) {
            let first = self.line_break();
            let breaks = self.flow_scalar_breaks()?;
            Self::fold(out, first, &breaks);
        } else {
            out.push_str(&whitespace);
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
                breaks.push(self.line_break());
            } else {
                return Ok(breaks);
            }
        }
    }

    /// `scan_plain` in the flow context, where indentation does not apply.
    fn plain(&mut self) -> String {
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
            out.push_str(&spaces);
            let text = self.take(length);
            out.push_str(&text);
            match self.plain_spaces() {
                Some(next) if !next.is_empty() && self.peek(0) != '#' => spaces = next,
                _ => break,
            }
        }
        out
    }

    /// `scan_plain_spaces`: the folded white space, or None where a document
    /// separator follows a line break.
    fn plain_spaces(&mut self) -> Option<String> {
        let mut length = 0;
        while self.peek(length) == ' ' {
            length += 1;
        }
        let whitespace = self.take(length);
        if !BREAKS.contains(&self.peek(0)) {
            return Some(whitespace);
        }
        let first = self.line_break();
        self.allow_simple_key = true;
        if self.document_separator() {
            return None;
        }
        let mut breaks = String::new();
        while self.peek(0) == ' ' || BREAKS.contains(&self.peek(0)) {
            if self.peek(0) == ' ' {
                self.forward(1);
            } else {
                breaks.push(self.line_break());
                if self.document_separator() {
                    return None;
                }
            }
        }
        let mut out = String::new();
        Self::fold(&mut out, first, &breaks);
        Some(out)
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    /// Where the scan ended, past the error a parser refusal names.
    end: usize,
    events: Vec<FlowEvent>,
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

    fn empty(&mut self) {
        self.events.push(FlowEvent::Scalar(String::new(), true));
    }

    fn node(&mut self) -> Result<(), Halt> {
        match self.tokens.get(self.at) {
            Some(Token::Scalar(value, plain)) => {
                self.events.push(FlowEvent::Scalar(value.clone(), *plain));
                self.at += 1;
                Ok(())
            }
            Some(Token::SequenceStart) => {
                self.events.push(FlowEvent::SequenceStart);
                self.at += 1;
                self.nested(Token::SequenceEnd)
            }
            Some(Token::MappingStart) => {
                self.events.push(FlowEvent::MappingStart);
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
                self.events.push(FlowEvent::End);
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
                    self.events.push(FlowEvent::MappingStart);
                }
                if self.is(&[Token::Value, Token::Entry, end.clone()]) {
                    self.empty();
                } else {
                    self.node()?;
                }
                if self.is(&[Token::Value]) {
                    self.at += 1;
                    if self.is(&[Token::Entry, end.clone()]) {
                        self.empty();
                    } else {
                        self.node()?;
                    }
                } else {
                    self.empty();
                }
                if in_sequence {
                    self.events.push(FlowEvent::End);
                }
            } else if !self.is(std::slice::from_ref(&end)) {
                self.node()?;
                if !in_sequence {
                    // A flow mapping entry without `?` or a simple key has
                    // an empty value: a `:` after it is refused.
                    self.empty();
                }
            }
        }
    }
}

/// PyYAML's reading of the flow collection whose `[` or `{` is at char
/// index `start` of `chars`, or `Refused` where PyYAML raises.
pub(crate) fn pyyaml_flow(chars: &[char], start: usize) -> Result<FlowRead, Refused> {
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
        deep: false,
    };
    while scanner.fetch()? {}
    let unchecked = FlowRead {
        checked: false,
        events: Vec::new(),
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
        depth: 0,
    };
    let stopped = match parser.node() {
        Ok(()) => false,
        Err(Halt::Property) => true,
        Err(Halt::Refused(refused)) => return Err(refused),
        Err(Halt::Deep) => return Ok(unchecked),
    };
    if !stopped && parser.at != scanner.tokens.len() {
        return Err(Refused(scanner.index));
    }
    Ok(FlowRead {
        checked: true,
        events: parser.events,
        end: scanner.index,
        stopped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(text: &str) -> Option<Vec<FlowEvent>> {
        let chars: Vec<char> = text.chars().collect();
        let start = chars.iter().position(|&c| c == '[' || c == '{').unwrap();
        pyyaml_flow(&chars, start).ok().map(|read| read.events)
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
}
