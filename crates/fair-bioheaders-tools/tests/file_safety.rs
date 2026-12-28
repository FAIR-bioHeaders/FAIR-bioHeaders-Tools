// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine against the shared file-safety cases (specs/021
//! contracts/host-file-safety.md FS-12): `check_paths`, `AtomicOutput`,
//! `migrate_path`, and the path outputs of strip and combine. The `race`
//! cases need the engine's test hooks and run in `src/migrate/file_tests.rs`.

#[path = "file_safety_cases/mod.rs"]
mod cases;

use cases::{
    Entry, Outcome, Scratch, applicable, differences, path, set_up, symlink, tag_holds, text, tree,
};
use fair_bioheaders_tools::migrate::{
    AtomicOutput, MigrateError, MigrateOptions, MigratePaths, MigrateStatus, UsageCode, check_paths,
};
use fair_bioheaders_tools::{CombineError, Container, Engine, EngineError, StripError};
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// A file that migrates.
const MIGRATES: &[u8] = include_bytes!("../../../examples/example.fhr.fasta");

/// Set in the child process that runs one case with a pipe as its standard
/// output: `CASE WRITER`.
const CHILD: &str = "FH_FILE_SAFETY_CHILD";

#[test]
fn the_case_file_matches_its_schema() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |p: PathBuf| -> Json {
        serde_json::from_slice(&std::fs::read(&p).unwrap_or_else(|e| panic!("{p:?}: {e}"))).unwrap()
    };
    let schema = read(
        root.join("../../specs/021-shared-binding-layer/contracts/file-safety-cases.schema.json"),
    );
    let cases = read(root.join("tests/data/file-safety/cases.json"));
    let validator = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = validator
        .iter_errors(&cases)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");

    let mut ids = std::collections::BTreeSet::new();
    for case in cases["cases"].as_array().unwrap() {
        let id = text(case, "id");
        assert!(ids.insert(id.to_owned()), "{id} twice");
        assert_eq!(
            cases::has_tag(case, "race"),
            case.get("hook").is_some(),
            "{id}: a race case is one with a hook"
        );
        let (call, profile) = (text(&case["call"], "op"), text(case, "profile"));
        let fits = match call {
            "write-output" => profile == "replace-or-in-place",
            "atomic-write" => profile == "replace-only" || case["call"]["commit"] == true,
            _ => profile == "replace-only",
        };
        assert!(fits, "{id}: {call} for {profile}");
    }

    // An entry names a case that is there, and the finding it waits for.
    let listed = read(root.join("tests/data/file-safety/expected-fail.json"));
    assert_eq!(listed["version"], 1);
    let mut seen = std::collections::BTreeSet::new();
    for entry in listed["entries"].as_array().unwrap() {
        assert!(!text(entry, "finding").is_empty());
        assert!(matches!(
            entry["on"].as_str(),
            None | Some("linux" | "macos" | "root")
        ));
        assert!(seen.insert((text(entry, "case"), text(entry, "writer"))));
        assert!(is_run(entry), "nothing runs {entry}");
    }
    // Such an entry would hide nothing and be noticed by nobody.
    for (case, writer) in [
        ("no-such-case", "strip_path"),
        ("sticky-is-not-copied", "strip"),
        ("fifo-input", "strip_path"),
        ("temporary-name", "combine_path"),
    ] {
        let entry = serde_json::json!({"case": case, "writer": writer});
        assert!(!is_run(&entry), "{entry}");
    }
}

/// Whether a test runs what an entry of `expected-fail.json` names, and so
/// notices when it passes: a case with one of its writers, on this platform
/// too when the entry's `on` holds here.
fn is_run(entry: &Json) -> bool {
    let (id, writer) = (text(entry, "case"), text(entry, "writer"));
    if id == "temporary-name" {
        return writer == "strip_path"; // strip_names_its_temporary_file_as_agreed
    }
    let here = entry["on"].as_str().is_some_and(cases::tag_holds);
    let runs = |case: &Json| text(case, "id") == id && writers(case).contains(&writer);
    match here {
        true => applicable(false).iter().chain(&applicable(true)).any(runs),
        false => cases::all().iter().any(runs),
    }
}

/// The engine's writers a case is for.
fn writers(case: &Json) -> Vec<&'static str> {
    let own = match text(&case["call"], "op") {
        "check-paths" => "check_paths",
        "migrate-file" => "migrate_path",
        _ => "AtomicOutput",
    };
    match text(case, "profile") {
        "replace-only" => vec![own],
        "replace-or-in-place" => vec!["strip_path", "combine_path"],
        _ => vec![own, "strip_path", "combine_path"],
    }
}

#[test]
fn every_case_that_holds_here_passes() {
    let mut ran = BTreeMap::new();
    for case in applicable(false) {
        for writer in writers(&case) {
            let id = text(&case, "id").to_owned();
            let found = if case.to_string().contains("\"/dev/stdout\"") {
                in_a_child(&id, writer)
            } else {
                run(&case, writer)
            };
            assert!(ran.insert((id, writer), found).is_none());
        }
    }
    println!("{} (case, writer) pairs ran", ran.len());
    cases::judge(&ran);
}

/// What the process's standard output is decides what `/dev/stdout` names:
/// such a case runs in a child whose standard output is a pipe.
fn in_a_child(id: &str, writer: &'static str) -> Vec<String> {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "one_case_with_a_pipe_as_standard_output"])
        .arg("--nocapture")
        .env(CHILD, format!("{id} {writer}"))
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    let found = errors
        .lines()
        .find_map(|l| l.strip_prefix("DIFFERENCES "))
        .unwrap_or_else(|| panic!("{id}: the child said {errors}"));
    let mut found: Vec<String> = serde_json::from_str(found).unwrap();
    let case = case_of(id);
    if case["call"]["op"] == "write-output" && found.is_empty() {
        let bytes = text(&case["call"], "bytes");
        if !String::from_utf8_lossy(&out.stdout).contains(bytes) {
            found.push("nothing on the standard output".into());
        }
    }
    found
}

fn case_of(id: &str) -> Json {
    let all = applicable(false);
    all.into_iter().find(|c| text(c, "id") == id).unwrap()
}

#[test]
fn one_case_with_a_pipe_as_standard_output() {
    let Ok(asked) = std::env::var(CHILD) else {
        return; // Only as the child of `in_a_child`.
    };
    let (id, writer) = asked.split_once(' ').unwrap();
    let case = case_of(id);
    let writer = writers(&case).into_iter().find(|w| *w == writer).unwrap();
    eprintln!("DIFFERENCES {}", Json::from(run(&case, writer)));
}

/// Run one case with one writer; what differs from its expectation.
fn run(case: &Json, writer: &'static str) -> Vec<String> {
    let scratch = Scratch::new(text(case, "id"));
    let dir = &scratch.0;
    set_up(dir, case);
    let call = &case["call"];
    if writer == "migrate_path" {
        let input = path(dir, &call["input"]);
        if input.is_file() {
            // In place: links to the input stay links to it.
            std::fs::write(&input, fixture(call["migrates"] == true)).unwrap();
        }
    }
    let before = tree(dir);
    let fifo = before
        .iter()
        .find(|(_, e)| e.kind == "other")
        .map(|(p, _)| p.clone());
    let (outcome, streamed) = match fifo {
        None => (perform(dir, case, writer, &before), None),
        Some(fifo) => beside_a_fifo(dir, case, writer, &before, &fifo),
    };
    differences(
        dir,
        case,
        &before,
        &outcome,
        streamed.as_deref(),
        // A combined file is a header, then the bytes.
        &|got, wanted| writer == "combine_path" && got.starts_with(b";~") && got.ends_with(wanted),
    )
}

/// A call with a FIFO in its directory: read, when the case expects output
/// from it. A call that waits for the FIFO's other end is let go after a
/// while, and its result is `blocked`.
fn beside_a_fifo(
    dir: &Path,
    case: &Json,
    writer: &'static str,
    before: &BTreeMap<PathBuf, Entry>,
    fifo: &Path,
) -> (Outcome, Option<Vec<u8>>) {
    let expected = case["expect"]["result"] == "ok";
    std::thread::scope(|scope| {
        let reader = expected.then(|| scope.spawn(|| std::fs::read(fifo).unwrap()));
        let call = scope.spawn(|| perform(dir, case, writer, before));
        let waiting = || {
            let start = Instant::now();
            while !call.is_finished() && start.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            !call.is_finished()
        };
        let blocked = waiting();
        // Opened for both, a FIFO waits for nobody, and lets both ends go.
        let release = || drop(std::fs::File::options().read(true).write(true).open(fifo));
        while !call.is_finished() || reader.as_ref().is_some_and(|r| !r.is_finished()) {
            if blocked || call.is_finished() {
                release();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let outcome = call.join().unwrap();
        let read = reader.map(|r| r.join().unwrap());
        let outcome = if blocked {
            Outcome::new("blocked")
        } else {
            outcome
        };
        (outcome, read)
    })
}

/// The input of a `migrate-file` case.
fn fixture(migrates: bool) -> Vec<u8> {
    if migrates {
        return MIGRATES.to_vec();
    }
    let m = Engine::new()
        .unwrap()
        .migrate_bytes(Container::Fasta, MIGRATES, &MigrateOptions::default())
        .unwrap();
    assert_eq!(m.status, MigrateStatus::Migrated);
    m.output.unwrap()
}

fn perform(
    dir: &Path,
    case: &Json,
    writer: &'static str,
    before: &BTreeMap<PathBuf, Entry>,
) -> Outcome {
    let engine = Engine::new().unwrap();
    let call = &case["call"];
    let at = |key: &str| path(dir, &call[key]);
    match writer {
        "check_paths" => {
            let mut paths = MigratePaths::new(path(dir, &call["roles"]["input"]));
            for (role, name) in call["roles"].as_object().unwrap() {
                let named = path(dir, name);
                match role.as_str() {
                    "input" => {}
                    "output" => paths.output = Some(named),
                    "report" => paths.report = Some(named),
                    "patch" => paths.patch = Some(named),
                    _ => paths.ledgers.push(named),
                }
            }
            migrate_outcome(check_paths(&paths).map(|()| "ok"))
        }
        "AtomicOutput" => {
            let target = at("target");
            let write = || {
                let mut output = AtomicOutput::create(&target)?;
                temporary_is_named_as_agreed(dir, before);
                output.write_all(text(call, "bytes").as_bytes())?;
                if call["commit"] == true {
                    output.commit()?;
                }
                Ok("ok")
            };
            migrate_outcome(write())
        }
        "migrate_path" => {
            let mut paths = MigratePaths::new(at("input"));
            paths.output = Some(at("output"));
            let options = MigrateOptions::default();
            let migrated = engine
                .migrate_path(Container::Fasta, &paths, &options)
                .and_then(|pending| pending.commit());
            let wanted = match call["migrates"] == true {
                true => MigrateStatus::Migrated,
                false => MigrateStatus::Unchanged,
            };
            if let Ok(m) = &migrated {
                if m.status != wanted {
                    return Outcome::new(format!("the status {}", m.status));
                }
                if wanted == MigrateStatus::Migrated {
                    let written = std::fs::read(at("output")).unwrap();
                    assert!(written == fixture(false), "not the migrated file");
                }
            }
            migrate_outcome(migrated.map(|_| "ok"))
        }
        _ => {
            // The bytes to write are the input's, unless the case has one.
            let own = Scratch::new("input");
            let input = match call.get("input") {
                Some(name) => path(dir, name),
                None => {
                    let input = own.0.join("in.fa");
                    std::fs::write(&input, text(call, "bytes")).unwrap();
                    input
                }
            };
            if writer == "strip_path" {
                return match engine.strip_path(Container::Fasta, &input, &at("target")) {
                    Ok(_) => Outcome::new("ok"),
                    Err(StripError::Engine(e)) => engine_outcome(&e),
                    Err(e) => Outcome::new(format!("{e:?}")),
                };
            }
            let record = engine.read_metadata(Container::Fasta, MIGRATES).unwrap();
            match engine.combine_path(&record, &input, Container::Fasta, &at("target"), &[]) {
                Ok(_) => Outcome::new("ok"),
                Err(CombineError::Engine(e)) => engine_outcome(&e),
                Err(e) => Outcome::new(format!("{e:?}")),
            }
        }
    }
}

/// FS-1: a written path that ends in a separator names a directory. With
/// none there it is an I/O error, and the file before the separator is
/// neither replaced nor created (Windows' own rename drops the separator).
#[test]
fn an_output_that_ends_in_a_separator_replaces_nothing() {
    let scratch = Scratch::new("separator");
    let input = scratch.0.join("in.fa");
    std::fs::write(&input, MIGRATES).unwrap();
    std::fs::write(scratch.0.join("out.fa"), "before").unwrap();
    let mut names = vec!["in.fa/", "out.fa/", "new.fa/", "new.fa//"];
    if cfg!(windows) {
        names.extend(["out.fa\\", "new.fa\\"]);
    }
    if tag_holds("needs-symlink-privilege") {
        let end = std::path::MAIN_SEPARATOR;
        let to_new = format!("new.fa{end}");
        symlink(Path::new(&to_new), &scratch.0.join("to-new")).unwrap();
        symlink(Path::new("out.fa"), &scratch.0.join("to-out")).unwrap();
        names.extend(["to-new", "to-out/"]);
    }
    let before = tree(&scratch.0);
    let engine = Engine::new().unwrap();
    let record = engine.read_metadata(Container::Fasta, MIGRATES).unwrap();
    for name in names {
        let output = scratch.0.join(name);
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(output.clone());
        let migrated = engine
            .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
            .and_then(|pending| pending.commit());
        let mut report = MigratePaths::new(&input);
        report.report = Some(output.clone());
        let stripped = engine.strip_path(Container::Fasta, &input, &output);
        let combined = engine.combine_path(&record, &input, Container::Fasta, &output, &[]);
        let outcomes = [
            migrate_outcome(migrated.map(|_| "ok")),
            migrate_outcome(check_paths(&report).map(|()| "ok")),
            migrate_outcome(AtomicOutput::create(&output).map(|_| "ok")),
            match stripped {
                Err(StripError::Engine(e)) => engine_outcome(&e),
                other => Outcome::new(format!("{other:?}")),
            },
            match combined {
                Err(CombineError::Engine(e)) => engine_outcome(&e),
                other => Outcome::new(format!("{other:?}")),
            },
        ];
        for outcome in outcomes {
            assert_eq!(outcome.result, "io", "{name}");
        }
        assert!(tree(&scratch.0) == before, "{name}");
    }
}

/// The target name of a temporary file's name in the form of FS-5
/// (`.NAME.fhmigrate-XXXXXX` or `.NAME.fhstrip-XXXXXX`), or `None`.
fn temporary_of(name: &str) -> Option<&str> {
    let (rest, random) = name.strip_prefix('.')?.split_at_checked(name.len() - 7)?;
    let form = random
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    let name = rest
        .strip_suffix(".fhmigrate-")
        .or_else(|| rest.strip_suffix(".fhstrip-"))?;
    form.then_some(name)
}

/// FS-5: beside the target, its name in the agreed form.
fn temporary_is_named_as_agreed(dir: &Path, before: &BTreeMap<PathBuf, Entry>) {
    let new: Vec<PathBuf> = tree(dir)
        .into_keys()
        .filter(|p| !before.contains_key(p))
        .collect();
    let [temporary] = new.as_slice() else {
        panic!("one temporary file, not {new:?}")
    };
    let name = temporary.file_name().unwrap().to_string_lossy();
    let of = temporary_of(&name).unwrap_or_else(|| panic!("{name:?}"));
    assert!(of.chars().count() <= 64 && of.len() <= 128 + 2, "{name:?}");
}

fn engine_outcome(e: &EngineError) -> Outcome {
    Outcome::new(match e {
        EngineError::Io { .. } => "io".into(),
        EngineError::State { .. } => "state".into(),
        EngineError::InvalidArgument { message }
            if message.contains("is the input file")
                || message.contains("must differ from the input files") =>
        {
            "same-file".into()
        }
        EngineError::InvalidArgument { .. } => "bad-options".into(),
        e => format!("{e:?}"),
    })
}

fn migrate_outcome(result: Result<&str, MigrateError>) -> Outcome {
    let e = match result {
        Ok(result) => return Outcome::new(result),
        Err(e) => e,
    };
    if let Some(e) = e.engine_error() {
        return engine_outcome(e);
    }
    match e.usage_code() {
        Some(UsageCode::BadOptions) => Outcome::new("bad-options"),
        Some(UsageCode::SameFile) => {
            let mut outcome = Outcome::new("same-file");
            // "A and B are the same file (...)" is all the API says.
            let message = e.to_string();
            if let Some((roles, _)) = message.split_once(" are the same file") {
                let roles = roles.rsplit(": ").next().unwrap();
                outcome.roles = roles.split(" and ").map(role).collect();
            }
            outcome
        }
        _ => Outcome::new(e.to_string()),
    }
}

/// A role as the engine's message names it, in the cases' words.
fn role(named: &str) -> String {
    match named {
        "the input" => "input".into(),
        "the output (-o)" => "output".into(),
        "--report" => "report".into(),
        "--patch" => "patch".into(),
        other => other.replace("--ledger #", "ledger "),
    }
}

/// F7: strip's temporary file is `.NAME.fhstrip-XXXXXX` (FS-5). Seen while
/// strip waits for a FIFO's bytes; combine makes its own the same way but
/// reads no FIFO.
#[cfg(unix)]
#[test]
fn strip_names_its_temporary_file_as_agreed() {
    let scratch = Scratch::new("strip-name");
    let (input, output) = (scratch.0.join("in.fa"), scratch.0.join("out.fa"));
    let made = std::process::Command::new("mkfifo").arg(&input).status();
    assert!(made.unwrap().success());
    let before = tree(&scratch.0);
    let name = std::thread::scope(|scope| {
        let call = scope.spawn(|| {
            let engine = Engine::new().unwrap();
            engine.strip_path(Container::Fasta, &input, &output)
        });
        let mut feed = std::fs::File::options().write(true).open(&input).unwrap();
        let start = Instant::now();
        let name = loop {
            let new = tree(&scratch.0)
                .into_keys()
                .find(|p| !before.contains_key(p));
            if let Some(new) = new {
                break new.file_name().unwrap().to_string_lossy().into_owned();
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no file came");
            std::thread::sleep(Duration::from_millis(2));
        };
        std::io::Write::write_all(&mut feed, b">s\nACGT\n").unwrap();
        drop(feed);
        call.join().unwrap().unwrap();
        name
    });
    let found = match temporary_of(&name) {
        Some("out.fa") => Vec::new(),
        _ => vec![format!("the temporary file is {name:?}")],
    };
    let ran = [(("temporary-name".to_owned(), "strip_path"), found)];
    cases::judge(&BTreeMap::from(ran));
}
