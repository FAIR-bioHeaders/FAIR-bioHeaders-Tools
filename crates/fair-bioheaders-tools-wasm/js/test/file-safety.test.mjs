// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The JavaScript host against the shared file-safety cases (specs/021
// contracts/host-file-safety.md FS-12): every `replace-only` case that
// applies here, with `checkPaths`, `AtomicOutput` and `migrateFile`. The
// runner mirrors the engine's (crates/fair-bioheaders-tools/tests/
// file_safety.rs). FH_WASM_MODULE is required; with FH_WASM_REQUIRE=1 (CI)
// a missing one fails instead of skipping.

import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import fsp from "node:fs/promises";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { execFileSync } from "node:child_process";
import { AtomicOutput, FhCore, FhError, checkPaths } from "../index.js";

const MODULE = process.env.FH_WASM_MODULE;
const REPO = new URL("../../../../", import.meta.url);
const CASES = JSON.parse(fs.readFileSync(new URL("crates/fair-bioheaders-tools/tests/data/file-safety/cases.json", REPO), "utf8")).cases;
const windows = process.platform === "win32";

test("the module is present (FH_WASM_REQUIRE)", { skip: process.env.FH_WASM_REQUIRE !== "1" }, () => {
  assert.ok(MODULE, "FH_WASM_MODULE is not set");
});

let own;
const engine = () => (own ??= FhCore.fromModule(new WebAssembly.Module(fs.readFileSync(MODULE)))).engine();
const MIGRATES = fs.readFileSync(new URL("examples/example.fhr.fasta", REPO));
const migrated = () => {
  const r = engine().migrate(MIGRATES);
  assert.equal(r.status, "migrated");
  return Buffer.from(r.output);
};

// A path under `dir` as the case names it: a string, or bytes.
function at(dir, name) {
  if (typeof name === "string") return `${dir}/${name}`;
  if (name.absolute !== undefined) return name.absolute;
  assert.ok(name.bytes_hex !== undefined && !windows, `a name this host cannot have: ${JSON.stringify(name)}`);
  return Buffer.concat([Buffer.from(`${dir}/`), Buffer.from(name.bytes_hex, "hex")]);
}
const key = (p) => Buffer.from(p).toString("latin1");
// A link's text. The cases write `/`; Windows follows only `\` in one.
const linkText = (name) => (typeof name === "string" ? (windows ? name.replaceAll("/", "\\") : name) : name.absolute);

async function scratch(fn) {
  const dir = fs.mkdtempSync(join(fs.realpathSync(tmpdir()), "fh-safety-js-"));
  try {
    return await fn(dir);
  } finally {
    for (const [p, e] of tree(dir)) if (e.kind === "dir") fs.chmodSync(Buffer.from(p, "latin1"), 0o755);
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

const probe = (fn) => {
  const dir = fs.mkdtempSync(join(tmpdir(), "fh-safety-js-probe-"));
  try {
    fn(dir);
    return true;
  } catch {
    return false;
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
};
const canLink = probe((dir) => fs.symlinkSync("target", join(dir, "link")));
const holdsPermissions = !probe((dir) => {
  fs.mkdirSync(join(dir, "ro"), { mode: 0o555 });
  fs.writeFileSync(join(dir, "ro", "file"), "");
});
const HOLDS = {
  unix: !windows,
  linux: process.platform === "linux",
  macos: process.platform === "darwin",
  windows,
  "non-utf8": process.platform === "linux",
  // Node replaces an unpaired surrogate: the host refuses such a name (FS-9).
  "windows-surrogate": false,
  "needs-symlink-privilege": canLink,
  "root-skips": holdsPermissions,
  race: true,
  "unicode-version-sensitive": true,
};

function setUp(dir, steps) {
  for (const step of steps) {
    const p = at(dir, step.path);
    if (step.op === "dir") fs.mkdirSync(p);
    else if (step.op === "file") fs.writeFileSync(p, step.bytes);
    else if (step.op === "symlink") fs.symlinkSync(linkText(step.to), p);
    else if (step.op === "hardlink") fs.linkSync(at(dir, step.to), p);
    else if (step.op === "fifo") execFileSync("mkfifo", [p]);
    else if (step.op === "device") fs.symlinkSync("/dev/null", p);
    else if (step.op === "readonly-attr") fs.chmodSync(p, 0o444);
    else assert.equal(step.op, "chmod");
    if (step.mode !== undefined) {
      const mode = Number(step.mode);
      fs.chmodSync(p, mode);
      assert.equal(fs.statSync(p).mode & 0o7777, mode, "the file system did not keep the mode");
    }
  }
}

function entry(p) {
  let st;
  try {
    st = fs.lstatSync(p);
  } catch {
    return null;
  }
  const kind = st.isSymbolicLink() ? "link" : st.isDirectory() ? "dir" : st.isFile() ? "file" : "other";
  return {
    kind,
    mode: st.mode & 0o7777,
    bytes: kind === "file" ? fs.readFileSync(p).toString("latin1") : null,
    link: kind === "link" ? fs.readlinkSync(p) : null,
  };
}

// Everything under `dir`, its links not followed.
function tree(dir) {
  const out = new Map();
  const todo = [Buffer.from(dir)];
  while (todo.length > 0) {
    const from = todo.pop();
    for (const name of fs.readdirSync(from, { encoding: "buffer" })) {
      const p = Buffer.concat([from, Buffer.from("/"), name]);
      const e = entry(p);
      out.set(key(p), e);
      if (e.kind === "dir") todo.push(p);
    }
  }
  return out;
}

function differences(dir, c, before, outcome) {
  const out = [];
  const { expect } = c;
  if (outcome.result !== expect.result) out.push(`result ${outcome.result}, expected ${expect.result}${outcome.message ? ` (${outcome.message})` : ""}`);
  if (expect.roles && [...outcome.roles].sort().join() !== [...expect.roles].sort().join()) out.push(`roles ${outcome.roles}, expected ${expect.roles}`);
  for (const p of tree(dir).keys()) if (/\/\.[^/]*\.fh(migrate|strip)[^/]*$/.test(p)) out.push(`temporary file left: ${p}`);
  for (const check of expect.fs ?? []) {
    const p = at(dir, check.path);
    const now = entry(p);
    const bad = (what) => out.push(`${p}: ${what}`);
    if (check.unchanged && (now === null || JSON.stringify(now) !== JSON.stringify(before.get(key(p))))) bad("changed");
    if (check.exists !== undefined && (now !== null) !== check.exists) bad(`exists: ${now !== null}`);
    if (now === null) {
      if (["bytes", "mode", "is_link", "link_to"].some((k) => check[k] !== undefined)) bad("does not exist");
      continue;
    }
    if (check.bytes !== undefined && fs.readFileSync(p, "utf8") !== check.bytes) bad("other bytes");
    if (check.mode !== undefined && now.mode !== Number(check.mode)) bad(`mode 0o${now.mode.toString(8)}, expected ${check.mode}`);
    if (check.is_link !== undefined && (now.kind === "link") !== check.is_link) bad(`is a ${now.kind}`);
    if (check.link_to !== undefined && now.link !== linkText(check.link_to)) bad(`links to ${now.link}`);
  }
  return out;
}

function outcomeOf(e) {
  if (!(e instanceof FhError)) throw e;
  const result = { 5: "state", 6: "io" }[e.code] ?? e.reason;
  // "the A PATH and the B PATH are the same file" is all the API says.
  const roles = [...e.message.matchAll(/(?:^|and )the (input|output|report|patch|ledger \d+) /g)].map((m) => m[1]);
  return { result, roles, message: e.message };
}

// Another process at a moment of `migrateFile`: right before the input is
// opened, after the first pass, and before the commit.
function interfere(e, hook, { input, output }) {
  const replace = () => {
    fs.writeFileSync(`${input}.new`, fs.readFileSync(input));
    fs.renameSync(`${input}.new`, input);
  };
  let done = 0;
  if (hook === "replace-input-after-check") {
    const { open } = fsp;
    fsp.open = async (...args) => {
      if (String(args[0]) === input && done++ === 0) replace();
      return open(...args);
    };
    syncBuiltinESMExports();
    return () => {
      fsp.open = open;
      syncBuiltinESMExports();
      assert.ok(done > 0, "the hook did not run");
    };
  }
  const { migrateStream } = e;
  e.migrateStream = (options) => {
    const stream = migrateStream.call(e, options);
    const [method, act] =
      hook === "replace-input-between-passes"
        ? ["endHash", replace]
        : [
            "finish",
            () => {
              fs.rmSync(output, { force: true });
              fs.symlinkSync(input, output);
            },
          ];
    const real = stream[method];
    stream[method] = () => {
      const r = real.call(stream);
      act();
      done++;
      return r;
    };
    return stream;
  };
  return () => assert.equal(done, 1, "the hook did not run");
}

async function perform(dir, c, before) {
  const { call } = c;
  if (call.op === "check-paths") {
    const paths = { ledgers: [] };
    for (const [role, name] of Object.entries(call.roles)) {
      if (role.startsWith("ledger ")) paths.ledgers.push(at(dir, name));
      else paths[role] = at(dir, name);
    }
    await checkPaths(paths);
    return { result: "ok", roles: [] };
  }
  if (call.op === "atomic-write") {
    const out = await AtomicOutput.create(at(dir, call.target));
    const made = [...tree(dir).keys()].filter((p) => !before.has(p));
    assert.deepEqual(made, [key(out.temporary)]);
    // FS-5: beside the target, `.NAME.fhmigrate-XXXXXX`, NAME cut.
    const m = /\/\.([^/]*)\.fhmigrate-[a-z0-9]{6}$/.exec(made[0]);
    assert.ok(m !== null, made[0]);
    assert.ok(m[1].length <= 128 && [...Buffer.from(m[1], "latin1").toString("utf8")].length <= 64, made[0]);
    await out.write(Buffer.from(call.bytes));
    if (call.commit) await out.commit();
    await out.close();
    return { result: "ok", roles: [] };
  }
  assert.equal(call.op, "migrate-file");
  const paths = { input: at(dir, call.input), output: at(dir, call.output) };
  const e = engine();
  const settle = c.hook === undefined ? () => {} : interfere(e, c.hook, paths);
  let r;
  try {
    r = await e.migrateFile(paths.input, paths.output);
  } finally {
    settle();
  }
  if (r.status === "refused" && r.diagnostics.some((d) => d.code === "MIGRATE.input-changed")) return { result: "input-changed", roles: [] };
  assert.equal(r.status, call.migrates ? "migrated" : "unchanged");
  if (call.migrates) assert.deepEqual(fs.readFileSync(paths.output), migrated());
  return { result: "ok", roles: [] };
}

async function run(c) {
  return scratch(async (dir) => {
    setUp(dir, c.setup);
    if (c.call.op === "migrate-file") {
      const input = at(dir, c.call.input);
      // In place: links to the input stay links to it.
      if (fs.statSync(input, { throwIfNoEntry: false })?.isFile()) fs.writeFileSync(input, c.call.migrates ? MIGRATES : migrated());
    }
    const before = tree(dir);
    const outcome = await perform(dir, c, before).catch(outcomeOf);
    return differences(dir, c, before, outcome);
  });
}

const mine = CASES.filter((c) => c.profile !== "replace-or-in-place");
for (const c of mine) {
  const missing = c.tags.filter((t) => {
    assert.ok(t in HOLDS, `unknown tag ${t}`);
    return !HOLDS[t];
  });
  // A call that waits for a FIFO's other end fails by the timeout.
  test(`${c.rule} ${c.id}`, { skip: !MODULE || (missing.length > 0 && `not ${missing}`), timeout: 20_000 }, async (t) => {
    const found = await run(c);
    if (c.tags.includes("unicode-version-sensitive")) {
      // Node's own Unicode version decides (F9): recorded, not judged.
      t.diagnostic(`Unicode ${process.versions.unicode}: ${found.length === 0 ? "as the engine" : found.join("; ")}`);
      return;
    }
    assert.deepEqual(found, []);
  });
}

test("paths as Buffers and file URLs; what cannot be held exactly is refused (FS-9)", { skip: !MODULE }, async () => {
  await scratch(async (dir) => {
    const input = join(dir, "in put.fa");
    fs.writeFileSync(input, MIGRATES);
    const e = engine();
    const output = join(dir, "caf\u00e9 #1.fa");
    for (const form of [(p) => p, (p) => Buffer.from(p), (p) => new Uint8Array(Buffer.from(p)), pathToFileURL]) {
      assert.equal((await e.migrateFile(form(input), form(output))).status, "migrated");
      assert.deepEqual(fs.readFileSync(output), migrated());
      fs.rmSync(output);
      const out = await AtomicOutput.create(form(output));
      assert.equal(typeof out.temporary, "string");
      assert.ok(fs.statSync(out.temporary).isFile());
      await out.close();
      // One file, whatever the forms.
      await assert.rejects(checkPaths({ input, output: form(input) }), (x) => x.reason === "same-file");
      await assert.rejects(checkPaths({ input, output, report: form(output) }), (x) => x.reason === "same-file");
    }
    const refused = (x) => x instanceof FhError && x.code === 3 && x.reason === "bad-options";
    for (const p of ["", "a\0b", Buffer.from("a\0b"), Buffer.alloc(0), "a\ud800", new URL("https://example.org/a"), new URL("file:///a%2Fb"), 7, {}]) {
      await assert.rejects(checkPaths({ input, output: p }), refused, String(p));
      await assert.rejects(AtomicOutput.create(p), refused, String(p));
      await assert.rejects(e.migrateFile(input, p), refused, String(p));
      await assert.rejects(e.migrateFile(p, output), refused, String(p));
    }
    assert.deepEqual(fs.readdirSync(dir), ["in put.fa"]);
  });
});

test("every spelling of a descriptor is refused, whatever is behind it (FS-3)", { skip: process.platform !== "linux" }, async () => {
  await scratch(async (dir) => {
    const file = join(dir, "redirected");
    const fd = fs.openSync(file, "w");
    fs.symlinkSync("/dev", join(dir, "dev"));
    fs.symlinkSync(`/dev/fd/${fd}`, join(dir, "link"));
    fs.mkdirSync(join(dir, "fd"));
    try {
      const refused = (x) => x instanceof FhError && x.reason === "bad-options";
      for (const p of [`/dev/fd/${fd}`, `/dev//fd/${fd}`, `/proc/self/fd/${fd}`, `/proc/${process.pid}/fd/${fd}`, `${dir}/dev/stdout`, `${dir}/link`, "/dev/stdin", "/dev/stderr"]) {
        await assert.rejects(AtomicOutput.create(p), refused, p);
        await assert.rejects(checkPaths({ report: p }), refused, p);
      }
      // Such names elsewhere are ordinary.
      await checkPaths({ output: `${dir}/fd/1`, report: `${dir}/stdout` });
    } finally {
      fs.closeSync(fd);
    }
    assert.equal(fs.readFileSync(file, "utf8"), "");
  });
});

test("the sixteenth name taken is an I/O error, and nothing stays (FS-5)", async () => {
  await scratch(async (dir) => {
    const { open } = fsp;
    let asked = 0;
    fsp.open = async () => {
      asked++;
      throw Object.assign(new Error("taken"), { code: "EEXIST" });
    };
    syncBuiltinESMExports();
    try {
      await assert.rejects(AtomicOutput.create(join(dir, "out.fa")), (x) => x.code === 6);
    } finally {
      fsp.open = open;
      syncBuiltinESMExports();
    }
    assert.equal(asked, 16);
    assert.deepEqual(fs.readdirSync(dir), []);
  });
});

test("a write that fails leaves an output that cannot be committed", { skip: process.platform !== "linux" }, async () => {
  await scratch(async (dir) => {
    const target = join(dir, "out.fa");
    fs.writeFileSync(target, "before");
    const { open } = fsp;
    fsp.open = async (...args) => {
      const handle = await open(...args);
      handle.write = async () => {
        throw Object.assign(new Error("no space left"), { code: "ENOSPC" });
      };
      return handle;
    };
    syncBuiltinESMExports();
    let out;
    try {
      out = await AtomicOutput.create(target);
    } finally {
      fsp.open = open;
      syncBuiltinESMExports();
    }
    await assert.rejects(out.write(Buffer.from("x")), (x) => x.code === 6);
    await assert.rejects(out.write(Buffer.from("x")), (x) => x.code === 5);
    await assert.rejects(out.commit(), (x) => x.code === 5);
    await out.close();
    assert.deepEqual(fs.readdirSync(dir), ["out.fa"]);
    assert.equal(fs.readFileSync(target, "utf8"), "before");
  });
});
