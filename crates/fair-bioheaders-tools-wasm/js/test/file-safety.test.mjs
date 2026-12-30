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
import { gzipSync } from "node:zlib";
import { execFileSync } from "node:child_process";
import { AtomicOutput, FhCore, FhError, checkPaths } from "../index.js";

const MODULE = process.env.FH_WASM_MODULE;
const REPO = new URL("../../../../", import.meta.url);
const CASES = JSON.parse(fs.readFileSync(new URL("crates/fair-bioheaders-tools/tests/data/file-safety/cases.json", REPO), "utf8")).cases;
const windows = process.platform === "win32";

test("the module is present (FH_WASM_REQUIRE)", { skip: process.env.FH_WASM_REQUIRE !== "1" }, () => {
  assert.ok(MODULE, "FH_WASM_MODULE is not set");
  // Only a Windows user may lack the privilege; CI's has it, so no case is
  // left out there unnoticed.
  assert.ok(canLink || !process.env.CI, "no symbolic links here");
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
const slashes = (p) => (windows ? p.replaceAll("\\", "/") : p);
const key = (p) => slashes(Buffer.from(p).toString("latin1"));
// Another process puts a new file in the place of `input`, which may be open.
// Windows renames nothing over an open file, but lets it be moved away.
function replaceInput(input, bytes) {
  fs.writeFileSync(`${input}.new`, bytes);
  if (windows) fs.renameSync(input, `${input}.old`);
  fs.renameSync(`${input}.new`, input);
  if (windows) fs.rmSync(`${input}.old`);
}
// A link's text. The cases write `/`; Windows follows only `\` in one.
const linkText = (name) => (typeof name === "string" ? (windows ? name.replaceAll("/", "\\") : name) : name.absolute);

async function scratch(fn) {
  // `native` also writes out a short Windows name (`RUNNER~1`), as the host does.
  const dir = fs.mkdtempSync(join(fs.realpathSync.native(tmpdir()), "fh-safety-js-"));
  try {
    return await fn(dir);
  } finally {
    for (const [p, e] of tree(dir)) if (e.kind === "dir" || (windows && e.kind === "file")) fs.chmodSync(Buffer.from(p, "latin1"), 0o755);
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
  const replace = () => replaceInput(input, fs.readFileSync(input));
  let done = 0;
  if (hook === "replace-input-after-check") {
    const { open } = fsp;
    fsp.open = async (...args) => {
      if (slashes(String(args[0])) === slashes(input) && done++ === 0) replace();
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

const ran = new Set();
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
      // Only the outcome: the files are judged as in every case.
      const outcome = found.filter((f) => /^(result|roles) /.test(f));
      t.diagnostic(`Unicode ${process.versions.unicode}: ${outcome.length === 0 ? "as the engine" : outcome.join("; ")}`);
      found.splice(0, found.length, ...found.filter((f) => !outcome.includes(f)));
    }
    ran.add(c.id);
    assert.deepEqual(found, []);
  });
}

test("every case that applies here ran (FS-12)", { skip: !MODULE }, () => {
  assert.ok(mine.length >= 67, `${mine.length} cases`);
  // By the platform's own tags; the rest is what this user may do.
  const platform = { linux: ["unix", "linux", "non-utf8"], darwin: ["unix", "macos"], win32: ["windows"] }[process.platform] ?? ["unix"];
  const may = ["race", "unicode-version-sensitive", ...(canLink ? ["needs-symlink-privilege"] : []), ...(holdsPermissions ? ["root-skips"] : [])];
  const expected = mine.filter((c) => c.tags.every((t) => platform.includes(t) || may.includes(t))).map((c) => c.id);
  assert.deepEqual([...ran].sort(), expected.sort());
});

test("an output that ends in a separator never replaces the file before it", { skip: !MODULE }, async () => {
  await scratch(async (dir) => {
    const input = join(dir, "in.fa");
    fs.writeFileSync(input, MIGRATES);
    fs.writeFileSync(join(dir, "out.fa"), "before");
    fs.mkdirSync(join(dir, "d"));
    const links = canLink ? { link: "in.fa", "to-in": "in.fa/", "to-new": "new.fa/", "to-d": "d/" } : {};
    for (const [name, to] of Object.entries(links)) fs.symlinkSync(linkText(to), join(dir, name));
    const names = ["in.fa/", "in.fa//", "out.fa/", "new.fa/"];
    // Windows itself reads `in.fa/.` as `in.fa`.
    names.push(...(windows ? ["in.fa\\", "new.fa\\"] : ["in.fa/."]));
    if (canLink) names.push("link/", "to-in", "to-new");
    const io = (x) => x instanceof FhError && x.code === 6;
    for (const p of names.map((p) => `${dir}/${p}`)) {
      await assert.rejects(engine().migrateFile(input, p), io, p);
      await assert.rejects(AtomicOutput.create(p), io, p);
      await assert.rejects(AtomicOutput.create(Buffer.from(p)), io, p);
      if (!p.endsWith(".")) await assert.rejects(checkPaths({ input, output: `${dir}/x`, report: p }), io, p);
    }
    for (const d of ["d/", ...(canLink ? ["to-d", "to-d/"] : [])]) {
      await assert.rejects(engine().migrateFile(input, `${dir}/${d}`), (x) => x.reason === "bad-options", d);
    }
    assert.deepEqual(fs.readFileSync(input), MIGRATES);
    assert.equal(fs.readFileSync(join(dir, "out.fa"), "utf8"), "before");
    assert.deepEqual(fs.readdirSync(dir).sort(), ["d", "in.fa", "out.fa", ...Object.keys(links)].sort());
  });
});

test("a path is what it was at the call, whatever the caller does with its buffer", { skip: !MODULE }, async () => {
  await scratch(async (dir) => {
    const [input, output] = ["in.fa", "ou.fa"].map((n) => Buffer.from(join(dir, n)));
    fs.writeFileSync(input, MIGRATES);
    const url = pathToFileURL(join(dir, "url.fa"));
    const running = [engine().migrateFile(input, output), AtomicOutput.create(url)];
    input.write("zz.fa", input.length - 5);
    output.write("zz.fa", output.length - 5);
    url.pathname += ".other";
    assert.equal((await running[0]).status, "migrated");
    const out = await running[1];
    await out.commit();
    assert.deepEqual(fs.readdirSync(dir).sort(), ["in.fa", "ou.fa", "url.fa"]);
  });
});

test("an input replaced after the first pass or during the second is input-changed, for every kind of input", { skip: !MODULE }, async () => {
  const example = (kind) => fs.readFileSync(new URL(`examples/example.fhr.${kind}`, REPO));
  const kinds = { fasta: MIGRATES, gzip: gzipSync(MIGRATES), yaml: example("yaml"), json: example("json"), gfa: example("gfa") };
  for (const [kind, bytes] of Object.entries(kinds)) {
    for (const method of ["endHash", "pieces"]) {
      for (const chunkSize of [64, 2 ** 20]) {
        await scratch(async (dir) => {
          const [input, output] = [join(dir, `in.${kind}`), join(dir, `out.${kind}`)];
          fs.writeFileSync(input, bytes);
          assert.equal((await engine().migrateFile(input, null, { check: true })).status, "migrated", kind);
          const e = engine();
          const { migrateStream } = e;
          let done = false;
          e.migrateStream = (options) => {
            const stream = migrateStream.call(e, options);
            const real = stream[method];
            stream[method] = (...args) => {
              const r = real.apply(stream, args);
              if (!done) replaceInput(input, bytes);
              done = true;
              return r;
            };
            return stream;
          };
          const r = await e.migrateFile(input, output, { chunkSize });
          assert.ok(done);
          assert.equal(r.status, "refused", `${kind} ${method} ${chunkSize}`);
          assert.deepEqual(r.diagnostics.map((d) => d.code), ["MIGRATE.input-changed"]);
          assert.deepEqual(fs.readdirSync(dir), [`in.${kind}`]);
        });
      }
    }
  }
});

// The branches for Windows, as far as another system can run them; the
// cases themselves run there in CI's Windows lane (specs/021 PR-21).
test("as on Windows: a new output is put in place, a read-only one kept (FS-8)", { skip: windows }, async () => {
  await scratch(async (dir) => {
    const platform = Object.getOwnPropertyDescriptor(process, "platform");
    Object.defineProperty(process, "platform", { ...platform, value: "win32" });
    try {
      for (const mode of [undefined, 0o644, 0o444]) {
        const target = join(dir, `out-${mode}.fa`);
        if (mode !== undefined) fs.writeFileSync(target, "before", { mode });
        const out = await AtomicOutput.create(target);
        await out.write(Buffer.from("after"));
        if (mode === 0o444) await assert.rejects(out.commit(), (x) => x.code === 6 && /read-only/.test(x.message));
        else await out.commit();
        assert.equal(fs.readFileSync(target, "utf8"), mode === 0o444 ? "before" : "after");
      }
      await assert.rejects(AtomicOutput.create(Buffer.from([0x61, 0xff])), (x) => x.reason === "bad-options");
      await assert.rejects(AtomicOutput.create(`${dir}\\`), (x) => x.code === 6);
    } finally {
      Object.defineProperty(process, "platform", platform);
    }
    assert.equal(fs.readdirSync(dir).length, 3);
  });
});

// libuv 1.49 and 1.50 on Windows: `stat` of a path gives 0 (NTFS) or a part of
// the file's id (ReFS) for the device, `fstat` the volume's number.
test("as on Windows: a device number that `stat` gets wrong does not make one file two", { skip: !MODULE || windows }, async () => {
  const platform = Object.getOwnPropertyDescriptor(process, "platform");
  const versions = Object.getOwnPropertyDescriptor(process, "versions");
  const { stat } = fsp;
  const as = async (uv, dev, fn) => {
    Object.defineProperty(process, "platform", { ...platform, value: "win32" });
    Object.defineProperty(process, "versions", { ...versions, value: { ...process.versions, uv } });
    fsp.stat = async (...args) => {
      const st = await stat(...args);
      if (typeof st.dev === "bigint") st.dev = dev;
      return st;
    };
    syncBuiltinESMExports();
    try {
      await scratch(fn);
    } finally {
      fsp.stat = stat;
      syncBuiltinESMExports();
      Object.defineProperty(process, "platform", platform);
      Object.defineProperty(process, "versions", versions);
    }
  };
  const works = async (dir) => {
    const [input, output] = [join(dir, "in.fa"), join(dir, "out.fa")];
    fs.writeFileSync(input, MIGRATES);
    assert.equal((await engine().migrateFile(input, output)).status, "migrated");
    fs.linkSync(input, join(dir, "hard.fa"));
    await assert.rejects(engine().migrateFile(input, join(dir, "hard.fa")), (x) => x.reason === "same-file");
    // Still another file, by its index.
    const e = engine();
    const settle = interfere(e, "replace-input-after-check", { input, output });
    try {
      await assert.rejects(e.migrateFile(input, output), (x) => x.reason === "same-file");
    } finally {
      settle();
    }
  };
  await as("1.50.0", 0n, works);
  await as("1.50.0", 0x7_0000n, works);
  await as("1.51.0", 0n, works);
  // Elsewhere the device counts.
  await as("1.51.0", 0x7_0000n, async (dir) => {
    fs.writeFileSync(join(dir, "in.fa"), MIGRATES);
    await assert.rejects(engine().migrateFile(join(dir, "in.fa"), join(dir, "out.fa")), (x) => x.reason === "same-file");
  });
});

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
