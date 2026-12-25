// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The memory plans of `binding::room` against what the steps they are for
//! allocate (specs/021 T021, research R-04): a counting allocator charges
//! each block as dlmalloc does on wasm32, and every step's peak must stay
//! within the room planned for it. The sizes are this target's; the Wasm
//! module's room oracle measures the same plans there. One test, so nothing
//! else allocates meanwhile.

use fair_bioheaders_tools::Engine;
use fair_bioheaders_tools::binding::failure::Failure;
use fair_bioheaders_tools::binding::options;
use fair_bioheaders_tools::binding::room::{RoomPlan, no_reserve};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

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
        take(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(block(layout.size()), SeqCst);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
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
                    let start = text.find('[').unwrap_or(0);
                    let part = &json[start..json.len() - usize::from(text.ends_with('}'))];
                    let result = options::migrate_part(&engine, "edits", part, &mut reserve);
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
}
