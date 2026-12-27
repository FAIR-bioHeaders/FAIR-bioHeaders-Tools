// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What `saphyr-parser` queues before it returns an event. A token that may
//! turn out to be a key (`[a, b]: c`) is held, with every token after it,
//! until that is known. In the block context that is at most the line, or
//! 1,024 chars; inside a flow collection it is the next `,` or the
//! collection's end, however far. So a one-line list of 40,000 items is
//! queued whole before its first event, past `yaml_nodes`, which counts
//! events, and in Wasm that trapped when memory ended there (review of
//! specs/021 PR-10). The queue cannot be bounded from outside the parser, so
//! its size is counted first, by its token rules, and room reserved for it.
//! `tests/binding_room.rs` holds the count against what the parser takes.

/// Tokens a read may hold at once: a few are no matter.
const FEW: usize = 64;
/// The chars, so at most the tokens, a key can wait for in the block context.
const LINE: usize = 1024;
/// Bytes of a token in the queue (saphyr-parser 0.4: 52 in Wasm).
const TOKEN: usize = 56;
/// Bytes of a scalar's own buffer (the parser gives each at least 129).
const SCALAR: usize = 160;
/// Beside the queue, what `yaml_flow`'s check of the collection holds: a
/// token of its own and the text as chars (these grow fallibly), and the
/// scalars' texts as they grow.
const CHECKED_TOKEN: usize = 32;
const PER_TEXT_BYTE: usize = 7;

/// The tokens the parser holds at once, at most.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queued {
    pub tokens: usize,
    /// The buffers of those with a text of their own.
    pub scalars: usize,
}

impl Queued {
    fn add(&mut self, tokens: usize, scalars: usize) {
        self.tokens = self.tokens.saturating_add(tokens);
        self.scalars = self.scalars.saturating_add(scalars);
    }

    fn cover(&mut self, other: Queued) {
        self.tokens = self.tokens.max(other.tokens);
        self.scalars = self.scalars.max(other.scalars);
    }

    /// The slots of the queue: it grows by doubling. Beside the tokens
    /// counted, those before the collection on its line, where a key may
    /// wait for up to [`LINE`] chars (a dozen aliases before a list of
    /// 524,283 items took the queue past a doubling; review of PR-10).
    pub fn slots(self) -> usize {
        self.tokens
            .saturating_add(LINE + 8)
            .checked_next_power_of_two()
            .unwrap_or(usize::MAX)
    }
}

/// The room to queue the tokens of `text` (0: a few at a time).
pub(crate) fn room(text: &str) -> usize {
    let queued = queued(text);
    if queued.tokens <= FEW {
        return 0;
    }
    // The old queue is held while it is copied to one twice its size.
    queued
        .slots()
        .saturating_mul(TOKEN / 2 * 3)
        .saturating_add(queued.scalars.saturating_mul(SCALAR))
        .saturating_add(queued.tokens.saturating_mul(CHECKED_TOKEN))
        .saturating_add(text.len().saturating_mul(PER_TEXT_BYTE))
}

/// An upper bound of what the parser queues of `text`'s flow collections, in
/// linear time. A bracket that cannot be told from one inside a plain scalar
/// counts as a collection. One in a comment or a quoted scalar may do so too,
/// and its first quote then hides what follows: so a collection with a quote
/// or a comment is counted, and the search goes on from there, not its end.
pub fn queued(text: &str) -> Queued {
    let bytes = text.as_bytes();
    let mut most = Queued::default();
    // Of the line: its collections so far (a key may span them), the last
    // byte that is not blank, whether a key or value came before, and an
    // alias, anchor or tag.
    let mut line = Queued::default();
    let (mut last, mut content, mut named) = (None, false, false);
    // Where the collections counted so far end, and the bytes read for them.
    let (mut counted, mut work) = (0, 0usize);
    let mut at = 0;
    while let Some(&b) = bytes.get(at) {
        at += 1;
        match b {
            b'%' if last.is_none_or(|b| b == 0xBF) => {
                let (words, end) = directive(bytes, at);
                line.add(words, words);
                most.cover(line);
                at = end;
            }
            b'\n' | b'\r' => {
                line = Queued::default();
                (last, content, named) = (None, false, false);
                continue;
            }
            b' ' | b'\t' => continue,
            b'[' | b'{' if named || !in_plain(last) => {
                // After a key's `:` a collection is not a key itself.
                let value = last == Some(b':') && content && !named;
                let found = collection(bytes, at - 1);
                work += found.end - at + 1;
                if work > WORK * bytes.len() {
                    most.cover(at_most(&bytes[at - 1..]));
                    return most;
                }
                if at > counted {
                    line.add(found.whole.tokens, found.whole.scalars);
                    counted = found.end;
                }
                most.cover(if value { found.held } else { found.whole });
                if !value {
                    most.cover(line);
                }
                at = found.doubt.unwrap_or(found.end);
                (last, content) = (Some(b']'), true);
                continue;
            }
            b'*' | b'&' | b'!' => named = true,
            b'-' | b'?' | b':' => {}
            _ => content = true,
        }
        last = Some(b);
    }
    most
}

/// The words of the directive (`%YAML 1.2`) whose name starts at `at`, which
/// keeps each of them, and where its line ends.
fn directive(bytes: &[u8], at: usize) -> (usize, usize) {
    let end = memchr::memchr2(b'\n', b'\r', &bytes[at..]).map_or(bytes.len(), |n| at + n);
    let blanks = bytes[at..end].iter().filter(|b| matches!(b, b' ' | b'\t'));
    (blanks.count() + 1, end)
}

/// Whether `at` starts a line (a byte order mark may stand before it).
fn line_start(bytes: &[u8], at: usize) -> bool {
    at == 0 || matches!(bytes[at - 1], b'\n' | b'\r' | 0xBF)
}

/// Whether a document marker (`---`, `...`) is at `at`: a token in a flow
/// collection too, which it does not end.
fn marker(bytes: &[u8], at: usize) -> bool {
    matches!(bytes.get(at..at + 3), Some(b"---" | b"..."))
        && matches!(bytes.get(at + 3), None | Some(b' ' | b'\t' | b'\n' | b'\r'))
        && line_start(bytes, at)
}

/// Whether a bracket after `last` on its line is part of a plain scalar.
fn in_plain(last: Option<u8>) -> bool {
    // The byte order mark's last byte, and what may end a token or stand
    // before one, are not.
    last.is_some_and(|b| {
        !matches!(
            b,
            0xBF | b'-' | b'?' | b':' | b']' | b'}' | b'"' | b'\'' | b'>' | b'|'
        )
    })
}

/// How often the text may be read over: as deep as collections with quotes
/// are nested, one in another.
const WORK: usize = 32;

/// The tokens of `bytes`, whatever they are part of: each is one of these
/// bytes, or a scalar (or a directive's word) after one, with up to two
/// buffers.
fn at_most(bytes: &[u8]) -> Queued {
    let marks = bytes
        .iter()
        .filter(|b| b",[]{}:?*&!\"'#-.%\n\r \t".contains(b))
        .count();
    Queued {
        tokens: marks.saturating_mul(5).saturating_add(1),
        scalars: marks.saturating_add(1).saturating_mul(2),
    }
}

/// A flow collection: the most tokens from one of its `,` to the next, all
/// its tokens, past its first quote or comment, and where it ends.
struct Collection {
    held: Queued,
    whole: Queued,
    doubt: Option<usize>,
    end: usize,
}

fn collection(bytes: &[u8], mut at: usize) -> Collection {
    let start = at;
    let mut doubt = None;
    let mut held = Queued::default();
    let mut whole = Queued::default();
    let mut item = Queued::default();
    let mut depth = 0usize;
    // Whether each of the innermost 128 collections is a mapping.
    let mut mappings = 0u128;
    let is_space = |b: Option<&u8>| matches!(b, None | Some(b' ' | b'\t' | b'\n' | b'\r'));
    let is_flow = |b: Option<&u8>| matches!(b, Some(b',' | b'[' | b']' | b'{' | b'}'));
    // Past an alias's, anchor's or tag's name.
    let name = |mut at: usize| {
        while !is_space(bytes.get(at)) && !is_flow(bytes.get(at)) {
            at += 1;
        }
        at
    };
    let find = |at: usize, what: u8| {
        memchr::memchr(what, bytes.get(at..).unwrap_or_default())
            .map_or(bytes.len(), |n| at + n + 1)
    };
    while let Some(&b) = bytes.get(at) {
        // A mark that starts a line is skipped, as white space is.
        if b == 0xEF && bytes[at..].starts_with("\u{feff}".as_bytes()) {
            at += 3;
            continue;
        }
        if marker(bytes, at) {
            at += 3;
            whole.add(1, 0);
            item.add(1, 0);
            continue;
        }
        at += 1;
        if matches!(b, b'"' | b'\'' | b'#') {
            doubt.get_or_insert(at);
        }
        let (tokens, scalars) = match b {
            b' ' | b'\t' | b'\n' | b'\r' => continue,
            // A comment after a value's `:`, or the text `:#`: which, depends
            // on what the parser took before it.
            b'#' if at > 1 && bytes[at - 2] == b':' => {
                let rest = at_most(&bytes[start..]);
                return Collection {
                    held: rest,
                    whole: rest,
                    doubt: None,
                    end: bytes.len(),
                };
            }
            b'%' if line_start(bytes, at - 1) => {
                let (words, end) = directive(bytes, at);
                at = end;
                (words, words)
            }
            b'#' => {
                at += memchr::memchr2(b'\n', b'\r', &bytes[at..]).unwrap_or(bytes.len() - at);
                continue;
            }
            b'[' | b'{' => {
                depth += 1;
                mappings = mappings << 1 | u128::from(b == b'{');
                (1, 0)
            }
            b']' | b'}' => {
                depth -= 1;
                mappings >>= 1;
                (1, 0)
            }
            b',' => (1, 0),
            // With a key's start; in a list the pair is a mapping, with a
            // start and an end (past 128 levels it may be one).
            // Before other text it may be a scalar.
            b':' | b'?' => {
                let mapping = mappings & 1 == 1 && depth <= 128;
                let text = usize::from(!is_space(bytes.get(at)));
                (if mapping { 2 } else { 4 }, text)
            }
            b'"' => {
                loop {
                    match memchr::memchr2(b'"', b'\\', bytes.get(at..).unwrap_or_default()) {
                        None => break at = bytes.len(),
                        Some(n) if bytes[at + n] == b'"' => break at += n + 1,
                        Some(n) => at += n + 2,
                    }
                }
                (1, 1)
            }
            // A doubled quote reads as two scalars: the same end.
            b'\'' => {
                at = find(at, b'\'');
                (1, 1)
            }
            b'!' if bytes.get(at) == Some(&b'<') => {
                at = find(at, b'>');
                (1, 1)
            }
            b'*' | b'&' | b'!' => {
                at = name(at);
                (1, 1)
            }
            _ => {
                let from = at;
                while let Some(&c) = bytes.get(at) {
                    let ends = match c {
                        b'-' | b'.' => marker(bytes, at),
                        b':' => is_space(bytes.get(at + 1)) || is_flow(bytes.get(at + 1)),
                        b'#' => is_space(bytes.get(at - 1)),
                        _ => is_flow(Some(&c)),
                    };
                    if ends {
                        break;
                    }
                    at += 1;
                }
                // One of several words takes a buffer twice the size.
                let words = bytes[from..at].iter().any(|b| is_space(Some(b)));
                (1, 1 + usize::from(words))
            }
        };
        whole.add(tokens, scalars);
        item.add(tokens, scalars);
        if depth <= 1 {
            held.cover(item);
            if b == b',' {
                item = Queued::default();
            }
        }
        if depth == 0 {
            return Collection {
                held,
                whole,
                doubt,
                end: at,
            };
        }
    }
    held.cover(item);
    Collection {
        held,
        whole,
        doubt,
        end: bytes.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_that_may_be_a_key_is_counted_whole() {
        let long = format!("[{}]", vec!["a"; 1000].join(","));
        let tokens = |text: &str| queued(text).tokens;
        for before in [
            "",
            "  ",
            "- ",
            "- - ",
            "? ",
            "&a ",
            "&a",
            "*a ",
            "!t ",
            "!<t> ",
            "--- ",
            "\u{feff}",
            "a:\n  ",
            "[1]\n",
            "[1] ",
            "b: ['x']\n",
            "b: [1 # c\n]\n",
            "b: [\"]\", ']']\n",
            "a: &b ",
            "a: [",
            "a: [1, ",
            "a: {b: [2], c: ",
            "a: x\rb: [",
            "[\n--- ",
            "a: [\n... ",
            "'a' ",
            "\"a\nb\" ",
        ] {
            let found = tokens(&format!("{before}{long}\n[1, 2]\n"));
            assert!((2001..2020).contains(&found), "{before:?}: {found}");
        }
        assert_eq!(tokens(&format!("%A{}\n", " b".repeat(1000))), 1001);
        assert!(tokens(&format!("a: [{}]", "\n---\n...".repeat(500))) >= 1000);
        // Names need no `,` between them, and no key is known until one.
        for name in ["*a ", "&a ", "!a ", "'a'", "\"a\""] {
            let found = tokens(&format!("a: [{}]", name.repeat(1000)));
            assert!((1000..1010).contains(&found), "{name}: {found}");
        }
        // An item at a time after a key; text; many short ones.
        let field = format!("a: {long}\nb: {long}\n");
        let prose = "note: the half-open interval [0, 1), {see [2]}: x\n".repeat(1000);
        let short =
            "- {name: \"A B\", uri: 'https://x.org/#a'}\nx-note: a, b: c # d\n".repeat(1000);
        for text in ["", "a: 1\nb: x[1]\n", &field, &prose, &short] {
            assert!(
                tokens(text) <= 16,
                "{}: {}",
                &text[..text.len().min(40)],
                tokens(text)
            );
            assert_eq!(room(text), 0);
        }
        // A quote in a comment or a string hides nothing.
        for before in ["a: 1 # [\"\n", "a: \"\\\"[\" \n", "|\n [\"\n", "'[\"' "] {
            assert!(tokens(&format!("{before}{long}")) >= 2001, "{before}");
        }
        // However collections nest, the time is linear.
        assert!(tokens(&"[\"\n".repeat(200_000)) >= 200_000);
        // A mapping's pair is two scalars, their two marks and the `,`.
        let pairs = format!("{{{}}}", vec!["\"k\": \"v\""; 1000].join(","));
        assert_eq!(tokens(&pairs), 5001);
        assert_eq!(room("[a, b]"), 0);
    }
}
