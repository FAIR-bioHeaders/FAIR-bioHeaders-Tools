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

use fair_bioheaders_tools::Engine;
use fair_bioheaders_tools::binding::document::{KeyStyle, Sink, Walk, write};
use fair_bioheaders_tools::binding::failure::{Failure, code};
use fair_bioheaders_tools::binding::options;
use fair_bioheaders_tools::binding::room::{RoomPlan, no_reserve};
use fair_bioheaders_tools::migrate::MigrateError;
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
    done: [(usize, usize); 4],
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

    let mut worst = [(0.0f64, String::new()), (0.0, String::new())];
    let mut over = Vec::new();
    for (what, text) in &cases {
        for reader in ["migrate", "part", "engine", "entry"] {
            let mut steps = Steps {
                done: [(0, 0); 4],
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
                    // The second step's room holds an error of the build too,
                    // not the engine: its profile's tables are the same size
                    // whatever the options say.
                    let builds = options::engine(json, &mut no_reserve)
                        .is_ok_and(|builder| builder.build().is_ok());
                    let result = options::engine(json, &mut reserve).map(|builder| {
                        (!builds).then(|| builder.build().map_err(|error| Failure::from(&error)))
                    });
                    steps.close();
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
    assert!(over.is_empty(), "{} over their room: {over:#?}", over.len());

    without_a_large_block();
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
