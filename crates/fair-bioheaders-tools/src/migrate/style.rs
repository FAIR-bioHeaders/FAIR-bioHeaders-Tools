// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The spelling a rewrite drops (contracts/migrate.md M5.1): the YAML
//! comments of a header or metadata document, and the scalars written as
//! block scalars (`|`, `>`, with their indicators). Neither is part of the
//! record, so the engine's reader keeps neither; this is a side scan of the
//! same text with the same parser (`saphyr-parser` events, PyYAML's block
//! scalar rules from [`crate::yaml`]), run only on a text the reader has
//! already read. It changes nothing the reader decides.

use crate::yaml::{closing_quote, is_break, parent_indent, pyyaml_block_scalar};
use saphyr_parser::{Event, Parser, ScalarStyle};

/// What the side scan found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Styles {
    /// Each block scalar used as a value: its pointer and its indicator as
    /// written (`>-`, `|`, `|2+`, ...), in document order.
    pub(crate) blocks: Vec<(String, String)>,
    /// Each comment: its 1-based line in the text and its text (from `#`
    /// to the end of the line), in document order.
    pub(crate) comments: Vec<(usize, String)>,
}

/// A region of the text a comment cannot start in.
#[derive(Clone, Copy, Debug)]
enum Region {
    /// A plain or quoted scalar (start inclusive, end exclusive).
    Scalar { start: usize, end: usize },
    /// A block scalar: a comment may follow the indicators on their line
    /// (`indicators_end..eol`); the content runs to `content_end`.
    Block {
        start: usize,
        indicators_end: usize,
        eol: usize,
        content_end: usize,
    },
}

impl Region {
    fn start(self) -> usize {
        match self {
            Region::Scalar { start, .. } | Region::Block { start, .. } => start,
        }
    }

    fn end(self) -> usize {
        match self {
            Region::Scalar { end, .. } => end,
            Region::Block { content_end, .. } => content_end,
        }
    }
}

enum Frame {
    /// A mapping: the key whose value comes next, once read.
    Map { key: Option<String> },
    /// A sequence: the index of the next item.
    Seq { index: usize },
}

/// RFC 6901 escaping of one reference token.
fn token(text: &str) -> String {
    text.replace('~', "~0").replace('/', "~1")
}

/// The pointer of the node that comes next under `frames`.
fn child_pointer(frames: &[(Frame, String)]) -> String {
    match frames.last() {
        None => String::new(),
        Some((Frame::Map { key }, pointer)) => {
            format!("{pointer}/{}", token(key.as_deref().unwrap_or_default()))
        }
        Some((Frame::Seq { index }, pointer)) => format!("{pointer}/{index}"),
    }
}

/// After a value: the parent expects its next key or item.
fn advance(frames: &mut [(Frame, String)]) {
    match frames.last_mut() {
        Some((Frame::Map { key }, _)) => *key = None,
        Some((Frame::Seq { index }, _)) => *index += 1,
        None => {}
    }
}

/// Memory ran out holding the text's characters (M12: never an abort).
#[derive(Debug)]
pub(crate) struct OutOfMemory;

/// Scan `text` (a YAML document the engine's reader has read). A parse
/// error ends the scan with what was found before it. The character table
/// (four bytes a character) is reserved fallibly.
pub(crate) fn scan(text: &str) -> Result<Styles, OutOfMemory> {
    let mut chars: Vec<char> = Vec::new();
    chars
        .try_reserve_exact(text.chars().count())
        .map_err(|_| OutOfMemory)?;
    chars.extend(text.chars());
    let mut styles = Styles::default();
    let mut regions: Vec<Region> = Vec::new();
    let mut frames: Vec<(Frame, String)> = Vec::new();
    let mut starts: Vec<(usize, usize, bool)> = Vec::new();
    // Anchored scalars, for an alias used as a mapping key.
    let mut anchors: std::collections::HashMap<usize, String> = std::collections::HashMap::new();
    let mut parser = Parser::new_from_str(text);
    while let Some(Ok((event, span))) = parser.next() {
        match event {
            Event::Scalar(value, style, anchor, _) => {
                if anchor != 0 {
                    // Fallible, as the character table: a document of many
                    // anchored scalars is bounded by the text, not by us.
                    let mut copy = String::new();
                    copy.try_reserve_exact(value.len())
                        .map_err(|_| OutOfMemory)?;
                    copy.push_str(&value);
                    anchors.try_reserve(1).map_err(|_| OutOfMemory)?;
                    anchors.insert(anchor, copy);
                }
                let start = span.start.index();
                let is_key = matches!(frames.last(), Some((Frame::Map { key: None }, _)));
                match style {
                    ScalarStyle::Plain => regions.push(Region::Scalar {
                        start,
                        end: span.end.index(),
                    }),
                    ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => {
                        let end = closing_quote(&chars, start).unwrap_or(span.end.index());
                        regions.push(Region::Scalar { start, end });
                    }
                    ScalarStyle::Literal | ScalarStyle::Folded => {
                        let parent = parent_indent(&chars, &starts);
                        if let Ok(block) =
                            pyyaml_block_scalar(&chars, start, span.start.col(), parent)
                        {
                            regions.push(Region::Block {
                                start,
                                indicators_end: block.indicators_end,
                                eol: block.eol,
                                content_end: block.content_end,
                            });
                            if !is_key {
                                let indicator: String =
                                    chars[start..block.indicators_end].iter().collect();
                                styles.blocks.push((child_pointer(&frames), indicator));
                            }
                        }
                    }
                }
                if is_key {
                    if let Some((Frame::Map { key }, _)) = frames.last_mut() {
                        *key = Some(value.into_owned());
                    }
                } else {
                    advance(&mut frames);
                }
            }
            Event::MappingStart(..) | Event::SequenceStart(..) => {
                let is_map = matches!(event, Event::MappingStart(..));
                let in_mapping = matches!(frames.last(), Some((Frame::Map { .. }, _)));
                starts.push((span.start.index(), span.start.col(), !is_map && in_mapping));
                let pointer = child_pointer(&frames);
                frames.push((
                    if is_map {
                        Frame::Map { key: None }
                    } else {
                        Frame::Seq { index: 0 }
                    },
                    pointer,
                ));
            }
            Event::MappingEnd | Event::SequenceEnd => {
                starts.pop();
                frames.pop();
                advance(&mut frames);
            }
            // An alias is a node like a scalar: as a value it moves the
            // frame on, as a key it is the key, the anchored scalar's value
            // (#382 for the value case; review thread #381, style.rs:168: `a: &x 1\nb: *x\nc: |`
            // put `c`'s block under the wrong pointer). An alias of a
            // collection is no key a record can have; it gives the empty
            // key.
            Event::Alias(id) => {
                let is_key = matches!(frames.last(), Some((Frame::Map { key: None }, _)));
                if is_key {
                    let name = anchors.get(&id).cloned().unwrap_or_default();
                    if let Some((Frame::Map { key }, _)) = frames.last_mut() {
                        *key = Some(name);
                    }
                } else {
                    advance(&mut frames);
                }
            }
            Event::StreamEnd => break,
            _ => {}
        }
    }
    styles.comments = comments(&chars, &mut regions);
    Ok(styles)
}

/// The comments of `chars`: a `#` outside every scalar, at the start of a
/// line or after a space or tab, to the end of its line. Lines are counted
/// as the framer counts them (LF, CRLF or a lone CR ends one), not at
/// U+0085, U+2028 or U+2029, which YAML 1.1 also breaks at but which do not
/// end a line of the file: a comment's `line` is a line of the file.
fn comments(chars: &[char], regions: &mut [Region]) -> Vec<(usize, String)> {
    regions.sort_by_key(|r| r.start());
    let mut out = Vec::new();
    let mut next = 0;
    let mut line = 1;
    let mut i = 0;
    let mut previous: Option<char> = None;
    while i < chars.len() {
        let c = chars[i];
        if is_break(c) {
            if c == '\n' || (c == '\r' && chars.get(i + 1) != Some(&'\n')) {
                line += 1;
            }
            previous = Some(c);
            i += 1;
            continue;
        }
        while next < regions.len() && regions[next].end() <= i {
            next += 1;
        }
        let region = regions.get(next).copied().filter(|r| r.start() <= i);
        let after_blank = previous.is_none_or(|p| p == ' ' || p == '\t' || is_break(p));
        let starts_comment = c == '#'
            && match region {
                None => after_blank,
                Some(Region::Scalar { .. }) => false,
                Some(Region::Block {
                    indicators_end,
                    eol,
                    ..
                }) => (indicators_end..eol).contains(&i) && after_blank,
            };
        if starts_comment {
            let end = chars[i..]
                .iter()
                .position(|c| is_break(*c))
                .map_or(chars.len(), |n| i + n);
            out.push((line, chars[i..end].iter().collect()));
            previous = chars.get(end - 1).copied();
            i = end;
            continue;
        }
        previous = Some(c);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(text: &str) -> Vec<(String, String)> {
        scan(text).unwrap().blocks
    }

    fn comments(text: &str) -> Vec<(usize, String)> {
        scan(text).unwrap().comments
    }

    #[test]
    fn block_scalars_are_found_with_their_pointer_and_indicator() {
        let text = "a: >-\n  x\n  y\nb:\n- |\n  l1\n  l2\n- plain\nc:\n  d/e: |2+\n    z\n";
        assert_eq!(
            blocks(text),
            [
                ("/a".to_owned(), ">-".to_owned()),
                ("/b/0".to_owned(), "|".to_owned()),
                ("/c/d~1e".to_owned(), "|2+".to_owned()),
            ]
        );
    }

    #[test]
    fn an_alias_consumes_one_mapping_value_or_sequence_item() {
        let text = "a: &x 1\nb: *x\nc: |\n  text\nd:\n- *x\n- >-\n  more\n";
        assert_eq!(
            blocks(text),
            [
                ("/c".to_owned(), "|".to_owned()),
                ("/d/1".to_owned(), ">-".to_owned()),
            ]
        );
    }

    #[test]
    fn comments_outside_scalars_only() {
        let text = "# lead\na: 1 # trailing\nb: 'x # not' # yes\nc: \"y#z\"\nd: e#f\n\
                    g: |  # after indicator\n  # content, not a comment\n  more\n# after block\n";
        assert_eq!(
            comments(text),
            [
                (1, "# lead".to_owned()),
                (2, "# trailing".to_owned()),
                (3, "# yes".to_owned()),
                (6, "# after indicator".to_owned()),
                (9, "# after block".to_owned()),
            ]
        );
    }

    #[test]
    fn crlf_lines_count_once() {
        assert_eq!(
            comments("a: 1\r\n# two\r\nb: 2\r\n"),
            [(2, "# two".to_owned())]
        );
    }

    #[test]
    fn a_text_without_either_has_neither() {
        assert_eq!(
            scan("schema: x\nlist:\n- a\n- {b: c}\n").unwrap(),
            Styles::default()
        );
    }

    #[test]
    fn lines_are_the_framers_lines() {
        // U+0085, U+2028 and U+2029 inside a value do not end a line of
        // the file; a lone CR does (as the framer splits).
        assert_eq!(
            comments("a: 'x\u{2028}y\u{85}z\u{2029}w'\n# two\n"),
            [(2, "# two".to_owned())]
        );
        assert_eq!(
            comments("a: 1\r# two\rb: 2 # three\r"),
            [(2, "# two".to_owned()), (3, "# three".to_owned())]
        );
    }

    #[test]
    fn an_alias_is_a_node() {
        // Review thread #381 (style.rs:168).
        assert_eq!(
            blocks("a: &x 1\nb: *x\nc: |\n  z\n"),
            [("/c".to_owned(), "|".to_owned())]
        );
        assert_eq!(
            blocks("a: &x [1]\nl:\n- *x\n- >\n  z\n"),
            [("/l/1".to_owned(), ">".to_owned())]
        );
        // An alias as a mapping key is the anchored scalar's value.
        assert_eq!(
            blocks("k: &x name\nm:\n  *x : |\n    z\n"),
            [("/m/name".to_owned(), "|".to_owned())]
        );
    }
}
