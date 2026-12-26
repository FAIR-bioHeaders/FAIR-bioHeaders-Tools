// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The memory plans of `binding::room` against what the steps they are for
//! allocate (specs/021 T021, research R-04): a counting allocator charges
//! each block as dlmalloc does on wasm32, and every step's peak must stay
//! within the room planned for it. The sizes are this target's (the file
//! also passes on wasm32-wasip1, run by hand); the Wasm module's room oracle
//! measures the same plans there, `later_calls` among them. Live bytes are
//! counted, not address space: fragmentation is the oracle's to find. One
//! test, so nothing else allocates meanwhile.

use fair_bioheaders_tools::Container;
use fair_bioheaders_tools::Engine;
use fair_bioheaders_tools::binding::calls;
use fair_bioheaders_tools::binding::document::{
    KeyStyle, MigrationDocument, Sink, Walk, write, write_in_room,
};
use fair_bioheaders_tools::binding::failure::{Failure, code};
use fair_bioheaders_tools::binding::options;
use fair_bioheaders_tools::binding::room::{ENGINE_FIXED, RoomPlan, no_reserve};
use fair_bioheaders_tools::migrate::{MigrateError, MigratePhase};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// The largest block that can be had.
static LARGEST: AtomicUsize = AtomicUsize::new(usize::MAX);

/// A block with its header, rounded.
fn block(size: usize) -> usize {
    (size + 4).next_multiple_of(16)
}

fn take(size: usize) {
    let now = NOW.fetch_add(block(size), SeqCst) + block(size);
    PEAK.fetch_max(now, SeqCst);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() > LARGEST.load(SeqCst) {
            return std::ptr::null_mut();
        }
        take(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(block(layout.size()), SeqCst);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size > LARGEST.load(SeqCst) {
            return std::ptr::null_mut();
        }
        // A move holds both blocks.
        take(new_size);
        let out = unsafe { System.realloc(ptr, layout, new_size) };
        NOW.fetch_sub(block(layout.size()), SeqCst);
        out
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The steps of one call: each plan's room, and the most its step took.
struct Steps {
    done: [(usize, usize); 8],
    n: usize,
    start: usize,
}

impl Steps {
    fn next(&mut self, plan: &RoomPlan) -> Result<(), Failure> {
        self.close();
        self.done[self.n] = (plan.bytes, 0);
        self.n += 1;
        self.start = NOW.load(SeqCst);
        PEAK.store(self.start, SeqCst);
        Ok(())
    }

    fn close(&mut self) {
        if self.n > 0 {
            self.done[self.n - 1].1 = PEAK.load(SeqCst) - self.start;
        }
    }
}

/// `yaml_queue` against `saphyr-parser` itself: what the parser takes while it
/// reads a text, up to its end or its error, is within the queue counted for
/// it. The texts are random runs of what its scanner tells apart, so a rule
/// the count has wrong (a collection it ends early, a token it misses) shows.
fn yaml_queue(over: &mut Vec<String>) {
    use fair_bioheaders_tools::yaml_queue::{Queued, queued};
    let taken = |text: &str| {
        let start = NOW.load(SeqCst);
        PEAK.store(start, SeqCst);
        // As the reader: to an error, or past the depth limit.
        let mut depth = 0;
        for event in saphyr_parser::Parser::new_from_str(text) {
            use saphyr_parser::Event;
            match event {
                Err(_) => break,
                Ok((Event::SequenceStart(..) | Event::MappingStart(..), _)) => depth += 1,
                Ok((Event::SequenceEnd | Event::MappingEnd, _)) => depth -= 1,
                Ok(_) => {}
            }
            if depth > 64 {
                break;
            }
        }
        PEAK.load(SeqCst) - start
    };
    // The size of a token on this target, from two queues of empty lists: of
    // 3,901 tokens (4,096 slots) and 8,101 (8,192).
    let lists = |n: usize| taken(&format!("[{}]", vec!["[]"; n].join(",")));
    let token = ((lists(2700) - lists(1300)) * 2).div_ceil(4096 * 3) + 1;
    assert!((52..=160).contains(&token), "{token} bytes a token");
    let room = |slots: usize, q: Queued, text: usize| {
        // The parser's own state, and a line's 1,024 chars in the block
        // context, are in the fixed room of a read.
        let line = 2048 * token * 3 / 2 + 1024 * 16;
        (slots * token * 3 / 2 + q.scalars * 160).max(line) + text * 3 + (24 << 10)
    };
    let pieces = [
        "[",
        "[",
        "]",
        "]",
        "{",
        "}",
        ",",
        ", ",
        ": ",
        ":",
        "? ",
        "?",
        "- ",
        "-",
        "*a ",
        "*a",
        "&a ",
        "&a",
        "!t ",
        "!<t]> ",
        "!",
        "\"]\" ",
        "\"\\\"[\"",
        "'],'",
        "''",
        "'it''s]'",
        "\"",
        "'",
        "# ]\n",
        " # [\"\n",
        "#",
        "a",
        "a ",
        "b c",
        "é",
        "\u{feff}",
        "\n",
        "\n  ",
        "\r",
        "\r\n",
        "\t",
        " ",
        "a: ",
        "\na: ",
        "\n- ",
        "---",
        "\n--- ",
        "\n...\n",
        "| ",
        "|\n  ",
        "> ",
        "%",
        "@",
        "`",
        "\\",
        "1",
        "\u{85}",
        "\u{2028}",
    ];
    // By hand: FH_QUEUE_SEED for other texts, and more of them.
    let by_hand = std::env::var("FH_QUEUE_SEED").ok();
    let mut seed = by_hand.as_ref().map_or(1, |s| s.parse::<u64>().unwrap());
    seed = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as usize % n
    };
    // Forms these found, or a review did: what comes first, and what repeats.
    let found = [
        ("[", "*a "),
        ("a: [", "&a "),
        ("a: [", "!t "),
        ("b: ['x']\n[", "a,"),
        ("[1] [", "a,"),
        ("*a [", "a,"),
        ("&a[", "a,"),
        ("\u{feff}[", "a,"),
        ("[", "\n--- "),
        ("[", "\n...\na"),
        ("%A", " b"),
        ("a: 1 # [\"\n[", "a,"),
        ("a: \"\\\"[\"\n[", "a,"),
        ("[", "\n%A b"),
        ("[", ":#a: "),
        ("{", ":#,"),
        ("[", "{}?"),
        ("{", "{}?"),
        ("a: {b: [[", "a: b,"),
    ];
    // `line`: whether many tokens stand before the collection on its line, for
    // which `slots` has an allowance that would hide a miss elsewhere.
    let mut check = |text: &str, line: bool| {
        let (took, count) = (taken(text), queued(text));
        let slots = if line {
            count.slots()
        } else {
            (count.tokens + 40).next_power_of_two()
        };
        let room = room(slots, count, text.len());
        if took > room {
            let shown: String = text.chars().take(60).collect();
            over.push(format!("queue of {shown:?}: {took} of {room}, {count:?}"));
        }
        took > 3000 * token
    };
    for (first, run) in found {
        check(&format!("{first}{}", run.repeat(20_000)), false);
    }
    // Just under a doubling, with tokens before it on the line.
    for before in ["", "*a ", "&a !t ", "'a' "] {
        for n in [(1 << 14) - 5, (1 << 15) - 5, (1 << 17) - 5] {
            for line in [1, 12, 200] {
                let list = "a,".repeat(n);
                check(&format!("{}[{list}]", before.repeat(line)), true);
            }
        }
    }
    let mut held = 0;
    let rounds = if by_hand.is_some() { 20_000 } else { 3_000 };
    for _ in 0..rounds {
        // A start, then a long run the parser may queue, of one to three
        // pieces over and over.
        let mut text: String = (0..next(7)).map(|_| pieces[next(pieces.len())]).collect();
        text.push_str(["", "[", "[", "{", "a: [", "a: {", "\n["][next(7)]);
        let run: String = (0..=next(3)).map(|_| pieces[next(pieces.len())]).collect();
        // Not one length: each count is near a doubling sometimes.
        text.push_str(&run.repeat(3000 + next(3000)));
        text.push_str(["", "]", "}", "]: 1", "\n"][next(5)]);
        held += usize::from(check(&text, false));
    }
    // The runs do queue, or this shows nothing.
    assert!(held > rounds / 50, "{held} of {rounds} texts were queued");
}

#[test]
fn every_step_stays_within_its_plan() {
    let engine = Engine::new().unwrap();
    let list = |n: usize, item: &str| vec![item; n].join(",");
    let set = |value: &str| format!(r#"{{"edits":[{{"op":"set","path":"/x","value":{value}}}]}}"#);
    let remove =
        |kind: &str, path: &str| format!(r#"{{"{kind}":[{{"op":"remove","path":"{path}"}}]}}"#);
    let keys = |n: usize| {
        let keys: Vec<String> = (0..n).map(|i| format!("\"{i:x}\":0")).collect();
        format!("{{{}}}", keys.join(","))
    };
    let mut cases: Vec<(String, String)> = Vec::new();
    let mut case = |what: &str, text: String| cases.push((what.to_owned(), text));
    // Each vector and table just past where it grew.
    for n in [1, 4, 5, 16, 17, 33, 1025, 4097, 65_537] {
        case(&format!("{n} zeros"), set(&format!("[{}]", list(n, "0"))));
        case(&format!("{n} keys"), set(&keys(n)));
        case(
            &format!("{n} one-byte strings"),
            set(&format!("[{}]", list(n, r#""a""#))),
        );
        case(
            &format!("{n} empty objects"),
            set(&format!("[{}]", list(n, "{}"))),
        );
        case(
            &format!("{n} objects of one"),
            set(&format!("[{}]", list(n / 3 + 1, r#"{"":0}"#))),
        );
        case(
            &format!("{n} arrays of one"),
            set(&format!("[{}]", list(n / 2 + 1, "[0]"))),
        );
        case(
            &format!("a {n} byte string"),
            set(&format!("\"{}\"", "x".repeat(n))),
        );
        case(&format!("a {n} digit number"), set(&"7".repeat(n)));
        case(
            &format!("a {n} zero decimal"),
            set(&format!("1.{}", "0".repeat(n))),
        );
        case(
            &format!("a {n} byte label"),
            format!(r#"{{"label":"{}"}}"#, "x".repeat(n)),
        );
        for kind in ["operations", "edits"] {
            // Found by this test's first draft: P12's room missed them.
            case(
                &format!("{kind}: a pointer of {n} slashes"),
                remove(kind, &"/".repeat(n)),
            );
            case(
                &format!("{kind}: a pointer of {n} /a"),
                remove(kind, &"/a".repeat(n)),
            );
            let one = r#"{"op":"remove","path":"/a"}"#;
            case(
                &format!("{n} {kind}"),
                format!(r#"{{"{kind}":[{}]}}"#, list(n / 9 + 1, one)),
            );
            // Errors that quote what they refuse, escaped.
            for c in ["\u{7f}", "\u{80}", "\u{2028}", "\\u0001", "\\\""] {
                let long = c.repeat(n);
                case(
                    &format!("{kind}: a bad pointer of {n} {c:?}"),
                    remove(kind, &long),
                );
                case(
                    &format!("{kind}: a bad op of {n} {c:?}"),
                    format!(r#"{{"{kind}":[{{"op":"{long}","path":"/a"}}]}}"#),
                );
                case(
                    &format!("{kind}: a bad member of {n} {c:?}"),
                    format!(r#"{{"{kind}":[{{"op":"remove","path":"/a","{long}":0}}]}}"#),
                );
            }
        }
        for c in ["x", "\u{7f}", "\u{80}", "\u{2028}", "\\u0001"] {
            let long = c.repeat(n);
            // The engine's options and a ledger entry.
            for text in [
                format!(r#"{{"profile":"{long}"}}"#),
                format!(r#"{{"draft_lanes":["fht","{long}"]}}"#),
                format!(r#"{{"limits":{{"{long}":1}}}}"#),
                format!(
                    r#"{{"file":"{long}","header_type":"{long}","old":"{long}","new":"{long}"}}"#
                ),
                format!(r#"{{"file":"{long}","{long}":0}}"#),
            ] {
                case(&format!("{} ... of {n} {c:?}", &text[..8]), text);
            }
            case(
                &format!("an unknown key of {n} {c:?}"),
                format!("{{\"{long}\":0}}"),
            );
            case(
                &format!("a repeated key of {n} {c:?}"),
                format!("{{\"{long}\":0,\"{long}\":0}}"),
            );
            case(
                &format!("NaN under a key of {n} {c:?}"),
                format!("{{\"{long}\":NaN}}"),
            );
        }
        let ledger = format!(
            r#"{{"source":"{}","document":"{}"}}"#,
            "s".repeat(n),
            "\\u002c".repeat(n)
        );
        case(
            &format!("a {n} byte ledger"),
            format!(r#"{{"ledger":[{ledger}]}}"#),
        );
        case(
            &format!("{n} ledgers"),
            format!(
                r#"{{"ledger":[{}]}}"#,
                list(n / 9 + 1, r#"{"source":"","document":""}"#)
            ),
        );
        case(
            &format!("{n} lanes"),
            format!(r#"{{"draft_lanes":[{}]}}"#, list(n, r#""fht""#)),
        );
        case(&format!("{n} open arrays"), "[".repeat(n));
        case(&format!("{n} zeros, cut"), format!("[{}", list(n, "0")));
        // The PR-06 review's cases.
        let op = |op: &str, value: &str| {
            format!(r#"{{"operations":[{{"op":"{op}","path":"/x","value":{value}}}]}}"#)
        };
        case(
            &format!("add {n} zeros"),
            op("add", &format!("[{}]", list(n, "0"))),
        );
        case(
            &format!("test {n} strings"),
            op("test", &format!("[{}]", list(n, r#""ab""#))),
        );
        case(&format!("replace by {n} keys"), op("replace", &keys(n)));
        for kind in ["operations", "edits", "ledger", "zzz", "label"] {
            for item in ["0", "{}", r#""""#] {
                case(
                    &format!("{kind}: {n} of {item}"),
                    format!(r#"{{"{kind}":[{}]}}"#, list(n, item)),
                );
            }
        }
        for c in ["\u{7f}", "\\u001fx", "'\u{7f}"] {
            let long = c.repeat(n);
            case(
                &format!("a move with a path of {n} {c:?}"),
                format!(r#"{{"operations":[{{"op":"move","path":"{long}","from":"/b"}}]}}"#),
            );
            case(
                &format!("an add with no value and a path of {n} {c:?}"),
                format!(r#"{{"operations":[{{"op":"add","path":"/{long}"}}]}}"#),
            );
            case(
                &format!("a key of {n} {c:?} repeated after 17"),
                format!(
                    "{},\"{long}\":0,\"{long}\":0}}",
                    keys(17).trim_end_matches('}')
                ),
            );
            case(
                &format!("a key of {n} {c:?} repeated in a value"),
                set(&format!("{{\"{long}\":0,\"{long}\":0}}")),
            );
        }
        let no_value = format!(
            r#"{{"operations":[{{"op":"add","path":"{}"}}]}}"#,
            "/a".repeat(n)
        );
        case(
            &format!("an add with no value and a path of {n} /a"),
            no_value,
        );
        case(
            &format!("a pointer of {n} /~0"),
            remove("edits", &"/~0".repeat(n)),
        );
        case(
            &format!("a pointer of {n} /a, then bad"),
            remove("operations", &format!("{}/~", "/a".repeat(n))),
        );
        case(
            &format!("a pointer of {n} slashes, then bad"),
            remove("edits", &format!("{}~", "/".repeat(n))),
        );
        let add = r#"{"op":"add","path":"/a/b/c/d","value":[1]}"#;
        let edit = r#"{"op":"set","path":"/a/b","value":{"k":"v"}}"#;
        let some = n / 9 + 1;
        case(
            &format!("{n} adds"),
            format!(r#"{{"operations":[{}]}}"#, list(some, add)),
        );
        case(
            &format!("{n} sets"),
            format!(r#"{{"edits":[{}]}}"#, list(some, edit)),
        );
        case(
            &format!("{n} sets, then bad"),
            format!(r#"{{"edits":[{},0]}}"#, list(some, edit)),
        );
        let bad_op = format!(r#"{{"op":"{}","path":"/a"}}"#, "\u{7f}".repeat(n));
        case(
            &format!("{n} adds, then bad"),
            format!(r#"{{"operations":[{},{bad_op}]}}"#, list(some, add)),
        );
        let open = format!("{{\"{}\":", "\u{7f}".repeat(n / 50 + 1));
        case(
            &format!("NaN 50 deep under {n} bytes of keys"),
            set(&format!("{}NaN{}", open.repeat(50), "}".repeat(50))),
        );
        case(
            &format!("{n} overflowing decimals"),
            set(&format!("[{}]", list(n / 3 + 1, "1e999"))),
        );
        case(
            &format!("a decimal of {n} digits that overflows"),
            set(&format!("1{}.5e400", "0".repeat(n))),
        );
        case(
            &format!("a text of {n} bytes, cut"),
            format!("{{\"label\":\"{}", "x".repeat(n)),
        );
        case(
            &format!("a bad escape after {n} bytes"),
            format!("{{\"label\":\"{}\\q\"}}", "x".repeat(n)),
        );
        case(
            &format!("{n} nine-byte strings"),
            set(&format!("[{}]", list(n, r#""abcdefghi""#))),
        );
        let entry = r#"{"source":"abcdefghi","document":"abcdefghi"}"#;
        case(
            &format!("{n} ledgers, then bad"),
            format!(r#"{{"ledger":[{},0]}}"#, list(some, entry)),
        );
        case(
            &format!("{n} unknown limits"),
            format!(r#"{{"limits":{}}}"#, keys(n)),
        );
        case(
            &format!("{n} lanes, then bad"),
            format!(
                r#"{{"draft_lanes":[{},"{}"]}}"#,
                list(n, r#""fht""#),
                "\u{7f}".repeat(n)
            ),
        );
        case(
            &format!("a bad limit with {n} lanes"),
            format!(
                r#"{{"limits":{{"header_bytes":0}},"draft_lanes":[{}]}}"#,
                list(n, r#""fht""#)
            ),
        );
    }
    let deep = |open: &str, close: &str| set(&format!("{}0{}", open.repeat(60), close.repeat(60)));
    case("60 arrays deep", deep("[", "]"));
    case("60 objects deep", deep(r#"{"":"#, "}"));

    let mut worst = [(); 3].map(|()| (0.0f64, String::new()));
    let mut over = Vec::new();
    for (what, text) in &cases {
        for reader in ["migrate", "part", "engine", "entry"] {
            let mut steps = Steps {
                done: [(0, 0); 8],
                n: 0,
                start: 0,
            };
            let mut reserve = |plan: &RoomPlan| steps.next(plan);
            let json = text.as_bytes();
            match reader {
                "migrate" => {
                    let result = options::migrate(&engine, json, &mut reserve);
                    steps.close();
                    drop(result);
                }
                "part" => {
                    let key = ["operations", "ledger"]
                        .into_iter()
                        .find(|key| text.get(2..2 + key.len()) == Some(key))
                        .unwrap_or("edits");
                    let start = text.find('[').unwrap_or(0);
                    let end = json.len() - usize::from(start > 0 && text.ends_with('}'));
                    let part = &json[start..end];
                    let result = options::migrate_part(&engine, key, part, &mut reserve);
                    steps.close();
                    drop(result);
                }
                "engine" => {
                    // The last step's room holds an error of the build too,
                    // or the engine. That one is not measured here: its
                    // tables' room is for wasm32, and the Wasm module's room
                    // oracle measures them. An error is held to the rest of
                    // the room.
                    let builds = options::engine(json, &mut no_reserve)
                        .is_ok_and(|builder| builder.build().is_ok());
                    let result = options::engine(json, &mut reserve).map(|builder| {
                        (!builds).then(|| builder.build().map_err(|error| Failure::from(&error)))
                    });
                    steps.close();
                    if result.is_ok() {
                        steps.done[steps.n - 1].0 -= ENGINE_FIXED;
                    }
                    drop(result);
                }
                _ => {
                    let result = options::ledger_entry(&engine, json, &mut reserve);
                    steps.close();
                    drop(result);
                }
            }
            for (i, &(room, peak)) in steps.done[..steps.n].iter().enumerate() {
                let used = peak as f64 / room as f64;
                if used > worst[i].0 {
                    worst[i] = (used, format!("{reader}: {what} ({peak} of {room})"));
                }
                if peak > room {
                    over.push(format!("{reader}, step {i}: {what}: {peak} over {room}"));
                }
            }
        }
    }
    println!("{} texts; nearest to its room: {worst:#?}", cases.len());
    ledgers(&engine, &mut over);
    later_calls(&engine, &mut over);
    yaml_queue(&mut over);
    assert!(over.is_empty(), "{} over their room: {over:#?}", over.len());

    without_a_large_block();
}

/// Each step of a ledger merge, and of a migrate stream made with ledgers.
fn ledgers(engine: &Engine, over: &mut Vec<String>) {
    let digest = |i: usize| format!("{i:0>42}A=");
    let entry = |i: usize, file: &str| {
        let (old, new) = (digest(i), digest(i + 1_000_000));
        format!(r#"{{"file":{file},"header_type":"FHR","old":"{old}","new":"{new}"}}"#)
    };
    let ledger = |entries: &[String]| {
        format!(
            r#"{{"ledger_version":"1.0","entries":[{}]}}"#,
            entries.join(",")
        )
    };
    // What `{:?}` makes longest, plain text, and escapes that decode short.
    let texts = |n: usize| ["\u{7f}", "x", "\\u002c"].map(|c| format!("\"{}\"", c.repeat(n)));
    // A ledger's text and an entry's.
    let mut cases: Vec<(String, String, String)> = Vec::new();
    for n in [0, 1, 3, 4, 5, 7, 8, 14, 15, 28, 29, 57, 113, 1793, 28_673] {
        let many: Vec<String> = (0..n).map(|i| entry(i, "null")).collect();
        cases.push((format!("{n} entries"), ledger(&many), entry(n, r#""f""#)));
        let mut twice = many.clone();
        twice.extend(many.iter().cloned());
        cases.push((format!("{n} entries twice"), ledger(&twice), "null".into()));
        let junk = |item: &str| ledger(&vec![item.to_owned(); n]);
        cases.push((format!("{n} zeros"), junk("0"), String::new()));
        cases.push((format!("{n} empty entries"), junk("{}"), String::new()));
        cases.push((
            format!("{n} top level"),
            format!("{{\"a\":[{}]}}", vec!["0"; n].join(",")),
            String::new(),
        ));
    }
    for n in [1, 100, 5000, 100_000] {
        for text in texts(n) {
            let what = &text[..text.len().min(7)];
            let one = entry(1, &text);
            let conflict = one.replace(&digest(1_000_001), &digest(7));
            let both = ledger(&[one.clone(), conflict.clone()]);
            cases.push((
                format!("a label of {n} {what}"),
                ledger(std::slice::from_ref(&one)),
                entry(2, &text),
            ));
            cases.push((format!("a conflict in it, {n} {what}"), both, String::new()));
            cases.push((
                format!("a conflict of {n} {what}"),
                ledger(std::slice::from_ref(&one)),
                conflict,
            ));
            for key in ["old", "header_type", "zzz"] {
                let bad = |i: usize| {
                    let zeros = "0".repeat(i);
                    format!(r#"{{"{key}":{text},"old{zeros}":"","header_type":0}}"#)
                };
                cases.push((
                    format!("{key} is {n} {what}"),
                    ledger(&[bad(1)]),
                    String::new(),
                ));
            }
            // Keys this engine does not know, at the top and in entries.
            let unknown: Vec<String> = (0..6)
                .map(|i| {
                    let named = format!(
                        "{},\"{i}{}:0}}",
                        entry(i, "null").trim_end_matches('}'),
                        &text[1..]
                    );
                    named
                })
                .collect();
            let foreign = ledger(&unknown).replacen('{', &format!("{{{text}:0,"), 1);
            cases.push((
                format!("unknown keys of {n} {what}"),
                foreign,
                entry(9, "null"),
            ));
            let version = ledger(&[]).replace("\"1.0\"", &text);
            cases.push((format!("a version of {n} {what}"), version, String::new()));
        }
        // Both a later version, which is kept to be said, and a conflict.
        let label = format!("\"{}\"", "\u{7f}".repeat(n));
        let one = entry(1, &label);
        let conflict = one.replace(&digest(1_000_001), &digest(7));
        let version = format!("1.{}", "7".repeat(n));
        let both = ledger(&[one, conflict]).replacen("1.0", &version, 1);
        cases.push((
            format!("a later version and a conflict of {n}"),
            both,
            String::new(),
        ));
        let later = ledger(&[]).replace("1.0", &format!("1.{}", "7".repeat(n)));
        cases.push((format!("a later version of {n}"), later, String::new()));
    }
    let mut worst = [(); 3].map(|()| (0.0f64, String::new()));
    let mut check = |what: String, steps: &Steps| {
        for (i, &(room, peak)) in steps.done[..steps.n].iter().enumerate() {
            let used = peak as f64 / room as f64;
            let side = usize::from(what.starts_with("stream"));
            if used > worst[side].0 {
                worst[side] = (used, format!("{what}, step {i} ({peak} of {room})"));
            }
            if peak > room {
                over.push(format!("{what}, step {i}: {peak} over {room}"));
            }
        }
    };
    let quote = |text: &str| {
        let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    };
    let new = || Steps {
        done: [(0, 0); 8],
        n: 0,
        start: 0,
    };
    let first = ledger(&(0..5).map(|i| entry(i, "null")).collect::<Vec<_>>());
    for (what, text, new_entry) in &cases {
        let new_entry =
            options::ledger_entry(engine, new_entry.as_bytes(), &mut no_reserve).unwrap();
        let mut steps = new();
        let result = calls::ledger_merge(engine, text.as_bytes(), new_entry, &mut |plan| {
            steps.next(plan)
        });
        steps.close();
        drop(result);
        check(format!("merge: {what}"), &steps);
        // The same ledger as an option, after one that has some entries.
        for name in ["l", &"\u{7f}".repeat(what.len() * 50)] {
            let json = format!(
                r#"{{"ledger":[{{"source":"a","document":{}}},{{"source":"{name}","document":{}}}]}}"#,
                quote(&first),
                quote(text)
            );
            let options = options::migrate(engine, json.as_bytes(), &mut no_reserve).unwrap();
            let mut steps = new();
            let result = calls::migrate_stream(engine, Container::Fasta, options, &mut |plan| {
                steps.next(plan)
            });
            steps.close();
            drop(result);
            check(format!("stream: {what}"), &steps);
        }
    }
    println!("{} ledgers; nearest to its room: {worst:#?}", cases.len());
}

/// Each call of a migrate stream, against the room it reserves for the
/// options (their values are in the record, the changes and the needs) and
/// each document's against its own.
fn later_calls(engine: &Engine, over: &mut Vec<String>) {
    let input = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/example.fhr.fasta"
    ))
    .unwrap();
    let mut cases: Vec<(String, String)> = vec![("no options".into(), String::new())];
    let long = [
        ("1.0…", format!("1.{}", "0".repeat(300_000))),
        ("9…", "9".repeat(300_000)),
        ("a string", format!("\"{}\"", "x".repeat(300_000))),
        ("a DEL string", format!("\"{}\"", "\u{7f}".repeat(300_000))),
        (
            "a control string",
            format!("\"{}\"", "\\u0001".repeat(50_000)),
        ),
        ("9e-1000", "9e-1000".into()),
        ("0", "0".into()),
        ("deep", format!("{}0{}", "[".repeat(50), "]".repeat(50))),
        (
            "deep objects",
            format!("{}0{}", "{\"k\":".repeat(50), "}".repeat(50)),
        ),
    ];
    for n in [1usize, 5, 1025, 3000] {
        for (what, value) in &long {
            let value = if value.len() > 1000 && n > 1 {
                continue;
            } else {
                value
            };
            let ops: Vec<String> = (0..n)
                .map(|i| format!(r#"{{"op":"add","path":"/x{i}","value":{value}}}"#))
                .collect();
            cases.push((
                format!("{n} adds of {what}"),
                format!(r#"{{"operations":[{}]}}"#, ops.join(",")),
            ));
            let sets: Vec<String> = (0..n)
                .map(|i| format!(r#"{{"op":"set","path":"/y{i}","value":{value}}}"#))
                .collect();
            cases.push((
                format!("{n} sets of {what}"),
                format!(r#"{{"edits":[{}]}}"#, sets.join(",")),
            ));
            let items = vec![value.as_str(); n].join(",");
            cases.push((
                format!("{n} items of {what}"),
                format!(r#"{{"operations":[{{"op":"add","path":"/x","value":[{items}]}}]}}"#),
            ));
            let keys: Vec<String> = (0..n).map(|i| format!("\"k{i}\":{value}")).collect();
            cases.push((
                format!("{n} members of {what}"),
                format!(
                    r#"{{"edits":[{{"op":"set","path":"/x","value":{{{}}}}}]}}"#,
                    keys.join(",")
                ),
            ));
            // The same value replaced and tested over and over.
            let again: Vec<String> = (0..n / 3)
                .map(|_| format!(r#"{{"op":"replace","path":"/genome","value":{value}}},{{"op":"test","path":"/genome","value":{value}}}"#))
                .collect();
            if n > 1 {
                cases.push((
                    format!("{n} replaces by {what}"),
                    format!(r#"{{"operations":[{}]}}"#, again.join(",")),
                ));
            }
        }
    }
    for n in [1000, 200_000] {
        for c in ["x", "\u{7f}", "/", "/a"] {
            let path = format!("/{}", c.repeat(n));
            cases.push((
                format!("a label of {n} {c:?}"),
                format!(r#"{{"label":"{path}"}}"#),
            ));
            cases.push((
                format!("a path of {n} {c:?} removed"),
                format!(r#"{{"operations":[{{"op":"remove","path":"{path}"}}]}}"#),
            ));
            cases.push((
                format!("a path of {n} {c:?} set"),
                format!(r#"{{"edits":[{{"op":"set","path":"{path}","value":1}}]}}"#),
            ));
        }
    }
    let mut used: Vec<(f64, String)> = Vec::new();
    for (what, json) in &cases {
        let options = options::migrate(engine, json.as_bytes(), &mut no_reserve);
        // A value too deep for the reader is only read.
        let Ok(options) = options else { continue };
        let later = options.later;
        let mut steps = Steps {
            done: [(0, 0); 8],
            n: 0,
            start: 0,
        };
        let whole = calls::migrate_bytes(engine, Container::Fasta, &input, &options, &mut |plan| {
            steps.next(plan)
        });
        steps.close();
        drop(whole);
        for &(room, peak) in &steps.done[..steps.n] {
            used.push((
                peak as f64 / room as f64,
                format!("{what}, whole: {peak} of {room}"),
            ));
            if peak > room {
                over.push(format!("later: {what}, whole: {peak} over {room}"));
            }
        }
        let mut stream =
            match calls::migrate_stream(engine, Container::Fasta, options, &mut no_reserve) {
                Ok((stream, _)) => stream,
                Err(_) => continue,
            };
        let mut steps = Steps {
            done: [(0, 0); 8],
            n: 0,
            start: 0,
        };
        let mut out = Vec::new();
        let failed = (|| {
            steps.next(&later).unwrap();
            stream.hash(&input)?;
            steps.next(&later).unwrap();
            let done = match stream.end_hash()? {
                MigratePhase::Done(m) => m,
                _ => {
                    steps.next(&later).unwrap();
                    stream.write(&input, &mut out)?;
                    steps.next(&later).unwrap();
                    Box::new(stream.finish(&mut out)?)
                }
            };
            steps.close();
            let text = write_in_room(
                &MigrationDocument::new(&done, engine),
                KeyStyle::Snake,
                "x",
                &mut |plan| steps.next(plan),
            );
            steps.close();
            drop(text);
            Ok::<_, MigrateError>(())
        })()
        .map_err(Failure::migrate);
        steps.close();
        drop(failed);
        for (i, &(room, peak)) in steps.done[..steps.n].iter().enumerate() {
            used.push((
                peak as f64 / room as f64,
                format!("{what}, call {i}: {peak} of {room}"),
            ));
            if peak > room {
                over.push(format!("later: {what}, call {i}: {peak} over {room}"));
            }
        }
    }
    used.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!(
        "{} later calls; nearest to their room: {:#?}",
        used.len(),
        &used[..used.len().min(4)]
    );
}

/// What the layer does when a block it asks for cannot be had.
fn without_a_large_block() {
    struct Text(String);
    impl Walk for Text {
        fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
            sink.string(&self.0)
        }
    }
    let error = MigrateError::bad_options("m".repeat(100_000));
    let whole = Failure::migrate(error.clone());
    let doc = Text("x".repeat(100_000));
    assert_eq!(whole.message.len(), "bad-options: ".len() + 100_000);
    assert_eq!(write(&doc, KeyStyle::Snake).unwrap().len(), 100_002);
    LARGEST.store(50_000, SeqCst);
    let cut = Failure::migrate(error);
    let refused = write(&doc, KeyStyle::Snake);
    LARGEST.store(usize::MAX, SeqCst);
    // Code and reason as with memory; the message is its first KiB.
    assert_eq!((cut.code, cut.reason), (whole.code, whole.reason));
    let note = " [cut: memory ran out]";
    assert_eq!(cut.message, format!("{}{note}", &whole.message[..1024]));
    let refused = refused.unwrap_err();
    assert_eq!(refused.code, code::RANGE);
    assert!(refused.message.starts_with("the document of 100002 bytes "));
}
