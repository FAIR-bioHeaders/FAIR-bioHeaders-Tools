// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The JavaScript host's atomic write and same-file checks for migrate
// (specs/020 contracts/migrate.md M10.6, M13.1; interface 0.12): the module
// has no file system, so `migrateFile`, `checkPaths` and `AtomicOutput`
// are this host's own. A read-only directory, a failure before the rename,
// a status that writes nothing: the target is left as it was and no
// temporary file stays. FH_WASM_MODULE and FH_SPEC_34BBE21A (a corpus
// checkout) are required; with FH_WASM_REQUIRE=1 (CI) a missing input fails
// instead of skipping.

import { test } from "node:test";
import assert from "node:assert/strict";
import { chmodSync, linkSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { execFileSync } from "node:child_process";
import { AtomicOutput, FhCore, FhError, checkPaths } from "../index.js";

const MODULE = process.env.FH_WASM_MODULE;
const SPEC = process.env.FH_SPEC_34BBE21A;
const REQUIRE = process.env.FH_WASM_REQUIRE === "1";
const skip = !MODULE || !SPEC;
const posix = process.platform !== "win32";
// root ignores a directory's permission bits.
const root = typeof process.getuid === "function" && process.getuid() === 0;

test("required inputs are present (FH_WASM_REQUIRE)", { skip: !REQUIRE }, () => {
  assert.ok(MODULE, "FH_WASM_MODULE is not set");
  assert.ok(SPEC, "FH_SPEC_34BBE21A is not set");
});

const engine = () => FhCore.fromModule(new WebAssembly.Module(readFileSync(MODULE))).engine();
const corpus = (rel) => readFileSync(join(SPEC, "conformance", rel));

// A fresh directory with `input` (the corpus FASTA) and an existing
// `output` (some bytes that must survive any failure); `fn(dir, paths)`.
async function inDir(fn) {
  const dir = mkdtempSync(join(tmpdir(), "fh-migrate-atomic-"));
  try {
    const input = join(dir, "input.fhr.fa");
    const output = join(dir, "output.fhr.fa");
    writeFileSync(input, corpus("valid/fasta-lf.fhr.fasta"));
    writeFileSync(output, "the previous output\n");
    await fn(dir, { input, output });
  } finally {
    // A read-only directory left by a failed test must still be removed.
    chmodSync(dir, 0o700);
    rmSync(dir, { recursive: true, force: true });
  }
}

// No temporary file of ours is left in `dir`.
const noStray = (dir) => assert.deepEqual(readdirSync(dir).filter((n) => n.includes(".fhmigrate-")), []);
const code = (c, reason) => (e) => e instanceof FhError && e.code === c && (reason === undefined || e.reason === reason);

test("migrateFile: the output put in place with the target's mode, the input untouched, no temporary file", { skip }, async () => {
  await inDir(async (dir, { input, output }) => {
    const e = engine();
    if (posix) chmodSync(output, 0o640);
    const before = readFileSync(input);
    const r = await e.migrateFile(input, output, { chunkSize: 4096 });
    assert.equal(r.status, "migrated");
    assert.equal(r.output, undefined);
    assert.deepEqual(readFileSync(output), Buffer.from(e.migrate(before).output));
    assert.deepEqual(readFileSync(input), before);
    if (posix) assert.equal(statSync(output).mode & 0o777, 0o640);
    noStray(dir);
    // A new output is created; a second migrate of it is unchanged and
    // writes nothing.
    const fresh = join(dir, "fresh.fhr.fa");
    assert.equal((await e.migrateFile(input, fresh)).status, "migrated");
    const again = join(dir, "again.fhr.fa");
    assert.equal((await e.migrateFile(fresh, again)).status, "unchanged");
    assert.throws(() => statSync(again), /ENOENT/);
    noStray(dir);
  });
});

test("migrateFile: a read-only directory is FhError 6 and nothing is touched", { skip: skip || !posix || root }, async () => {
  await inDir(async (dir, { input, output }) => {
    const e = engine();
    const tampered = corpus("valid/fasta-lf.fhr.fasta");
    tampered[tampered.length - 2] = tampered[tampered.length - 2] === 0x41 ? 0x43 : 0x41;
    const bad = join(dir, "tampered.fhr.fa");
    writeFileSync(bad, tampered);
    chmodSync(dir, 0o500);
    try {
      await assert.rejects(e.migrateFile(input, output), code(6));
      await assert.rejects(e.migrateFile(input, join(dir, "new.fhr.fa")), code(6));
      // An input that does not migrate needs no temporary file: no writable
      // directory either (the temporary file is made after pass 1).
      assert.equal((await e.migrateFile(bad, output)).status, "refused");
      assert.equal((await e.migrateFile(input, output, { edits: [{ op: "remove", path: "/taxon/uri" }] })).status, "needs-input");
    } finally {
      chmodSync(dir, 0o700);
    }
    assert.equal(readFileSync(output, "utf8"), "the previous output\n");
    assert.deepEqual(readdirSync(dir).sort(), ["input.fhr.fa", "output.fhr.fa", "tampered.fhr.fa"]);
  });
});

test("migrateFile: refused, needs-input, a check and a usage error leave the target as it was", { skip }, async () => {
  await inDir(async (dir, { input, output }) => {
    const e = engine();
    const tampered = corpus("valid/fasta-lf.fhr.fasta");
    const last = tampered.length - 2;
    tampered[last] = tampered[last] === 0x41 ? 0x43 : 0x41;
    const bad = join(dir, "tampered.fhr.fa");
    writeFileSync(bad, tampered);
    assert.equal((await e.migrateFile(bad, output)).status, "refused");
    assert.equal((await e.migrateFile(input, output, { edits: [{ op: "remove", path: "/taxon/uri" }] })).status, "needs-input");
    // A check takes no output (it writes nothing); with one it is refused.
    await assert.rejects(e.migrateFile(input, output, { check: true }), code(3, "bad-options"));
    assert.equal((await e.migrateFile(input, null, { check: true })).status, "migrated");
    // An inherited `check` is not an option (own keys only).
    await assert.rejects(e.migrateFile(input, null, Object.create({ check: true })), code(3, "bad-options"));
    assert.equal((await e.migrateFile(input, output, Object.create({ check: true }))).status, "migrated");
    writeFileSync(output, "the previous output\n");
    await assert.rejects(e.migrateFile(input, output, { edits: [{ op: "remove", path: "/nope" }] }), (x) => code(3, "pointer-not-found")(x) && x.document !== null);
    // Unknown options are refused before any file is touched.
    await assert.rejects(e.migrateFile(input, output, { nope: 1 }), code(3));
    await assert.rejects(e.migrateFile(input, undefined), code(3, "bad-options"));
    assert.equal(readFileSync(output, "utf8"), "the previous output\n");
    noStray(dir);
  });
});

test("AtomicOutput: close without commit deletes the temporary file; a failed rename leaves the target as it was", { skip: !posix }, async () => {
  await inDir(async (dir, { output }) => {
    const a = await AtomicOutput.create(output);
    await a.write(new TextEncoder().encode("new bytes"));
    assert.ok(statSync(a.temporary).isFile());
    assert.match(a.temporary, /\/\.output\.fhr\.fa\.fhmigrate-[A-Za-z0-9]{6}$/);
    await a.close();
    await a.close();
    noStray(dir);
    assert.equal(readFileSync(output, "utf8"), "the previous output\n");
    await assert.rejects(a.write(new Uint8Array(1)), code(5));

    // The rename fails (the target became a directory after the output was
    // created): FhError 6, the temporary file deleted, the target kept.
    const target = join(dir, "becomes-a-directory");
    writeFileSync(target, "x");
    const b = await AtomicOutput.create(target);
    await b.write(new TextEncoder().encode("new bytes"));
    rmSync(target);
    mkdirSync(target);
    writeFileSync(join(target, "inside"), "kept");
    await assert.rejects(b.commit(), code(6));
    await assert.rejects(b.commit(), (x) => code(5)(x) && /commit failed/.test(x.message));
    await b.close();
    assert.equal(readFileSync(join(target, "inside"), "utf8"), "kept");
    noStray(dir);

    // A committed output: the new bytes in place, no temporary file.
    const c = await AtomicOutput.create(output);
    await c.write(new TextEncoder().encode("new bytes"));
    await c.commit();
    await c.close();
    assert.equal(readFileSync(output, "utf8"), "new bytes");
    await assert.rejects(c.write(new Uint8Array(1)), code(5));
    noStray(dir);

    // An output that exists and is not a regular file is refused.
    await assert.rejects(AtomicOutput.create(dir), code(3, "bad-options"));
  });
});

test("a symbolic output keeps the link and replaces its target", { skip: skip || !posix }, async () => {
  await inDir(async (dir, { input, output }) => {
    const link = join(dir, "link.fhr.fa");
    symlinkSync("output.fhr.fa", link);
    assert.equal((await engine().migrateFile(input, link)).status, "migrated");
    assert.ok(lstatSync(link).isSymbolicLink());
    assert.ok(readFileSync(output, "utf8").includes("v1.0.0"));
    noStray(dir);
  });
});

test("same-file: the input as output, a hard link, a symbolic link, a case-folded new name, a ledger as output", { skip: skip || !posix }, async () => {
  await inDir(async (dir, { input, output }) => {
    const e = engine();
    const before = readFileSync(input);
    const hard = join(dir, "hard.fhr.fa");
    linkSync(input, hard);
    const soft = join(dir, "soft.fhr.fa");
    symlinkSync("input.fhr.fa", soft);
    const dangling = join(dir, "dangling.fhr.fa");
    symlinkSync("New.fa", dangling);
    for (const [out, extra] of [
      [input, {}],
      [hard, {}],
      [soft, {}],
      [join(dir, ".", "input.fhr.fa"), {}],
      [join(dir, "New.fa"), { report: join(dir, "new.fa") }],
      [dangling, { report: join(dir, "NEW.FA") }],
      [output, { ledgers: [join(dir, "ledger.json"), output] }],
    ]) {
      await assert.rejects(e.migrateFile(input, out, extra), (x) => code(3, "same-file")(x) && x.document === null, out);
    }
    // The checks on their own; a ledger that is a directory.
    await assert.rejects(checkPaths({ input, output: join(dir, "a"), patch: join(dir, "A") }), code(3, "same-file"));
    await assert.rejects(checkPaths({ input, output, ledgers: [dir] }), code(3, "bad-options"));
    await assert.rejects(e.migrateFile(input, dir), code(3, "bad-options"));
    await checkPaths({ input, output, report: join(dir, "report.json"), ledgers: [join(dir, "ledger.json")] });
    assert.deepEqual(readFileSync(input), before);
    assert.equal(readFileSync(output, "utf8"), "the previous output\n");
    noStray(dir);
  });
});

test("same-file through `symlinked-dir/..`: the system's `..`, never a lexical one (review of P12, H2)", { skip: skip || !posix }, async () => {
  await inDir(async (dir) => {
    const e = engine();
    // real/in.fa, real/sub/, other/l -> ../real/sub: other/l/.. is real/.
    mkdirSync(join(dir, "real", "sub"), { recursive: true });
    mkdirSync(join(dir, "other"));
    symlinkSync(join("..", "real", "sub"), join(dir, "other", "l"));
    const input = join(dir, "real", "in.fa");
    writeFileSync(input, corpus("valid/fasta-lf.fhr.fasta"));
    const before = readFileSync(input);
    const via = `${join(dir, "other", "l")}/../in.fa`;
    await assert.rejects(e.migrateFile(via, input), code(3, "same-file"));
    await assert.rejects(e.migrateFile(input, via), code(3, "same-file"));
    await assert.rejects(checkPaths({ input, output: via }), code(3, "same-file"));
    assert.deepEqual(readFileSync(input), before);
    // A new output through it lands where the system puts it: real/out.fa.
    assert.equal((await e.migrateFile(input, `${join(dir, "other", "l")}/../out.fa`)).status, "migrated");
    assert.ok(statSync(join(dir, "real", "out.fa")).isFile());
    assert.throws(() => statSync(join(dir, "other", "out.fa")), /ENOENT/);
    // So does a new name compared with another new one.
    await assert.rejects(checkPaths({ input, output: `${join(dir, "other", "l")}/../new.fa`, report: join(dir, "real", "NEW.fa") }), code(3, "same-file"));
  });
});

test("migrateFile: a missing input is FhError 6, a directory bad-options, both before anything is written", { skip }, async () => {
  await inDir(async (dir, { output }) => {
    const e = engine();
    await assert.rejects(e.migrateFile(join(dir, "missing.fa"), output), code(6));
    await assert.rejects(e.migrateFile(dir, output), code(3, "bad-options"));
    await assert.rejects(e.migrateFile(join(dir, "missing", "in.fa"), output), code(6));
    assert.equal(readFileSync(output, "utf8"), "the previous output\n");
    noStray(dir);
  });
});

test("migrateFile: a FIFO input is bad-options at once, never a blocked open (review of P12, round 2)", { skip: skip || !posix }, async () => {
  await inDir(async (dir, { input, output }) => {
    const fifo = join(dir, "pipe.fa");
    try {
      execFileSync("mkfifo", [fifo]);
    } catch {
      return; // no mkfifo here
    }
    const e = engine();
    // No writer: an open that blocked would hang this test.
    await assert.rejects(e.migrateFile(fifo, output), code(3, "bad-options"));
    // A check with an output is refused before the input is read, whatever
    // the input's status (here one that does not migrate).
    const tampered = readFileSync(input);
    tampered[tampered.length - 2] = tampered[tampered.length - 2] === 0x41 ? 0x43 : 0x41;
    const bad = join(dir, "tampered.fhr.fa");
    writeFileSync(bad, tampered);
    await assert.rejects(e.migrateFile(bad, output, { check: true }), code(3, "bad-options"));
    assert.equal(readFileSync(output, "utf8"), "the previous output\n");
    rmSync(fifo);
    noStray(dir);
  });
});

test("migrateFile: the output takes the target's permission bits, never setuid, setgid or sticky (review of P12, round 4)", { skip: skip || !posix }, async () => {
  await inDir(async (dir, { input, output }) => {
    const e = engine();
    // The input's special bits never reach a new output; the target's
    // permission bits are kept, its special bits dropped.
    chmodSync(input, 0o7755);
    chmodSync(output, 0o7640);
    const special = statSync(output).mode & 0o7000;
    assert.equal((await e.migrateFile(input, output)).status, "migrated");
    assert.equal(statSync(output).mode & 0o7777, 0o640);
    const fresh = join(dir, "fresh.fhr.fa");
    assert.equal((await e.migrateFile(input, fresh)).status, "migrated");
    assert.equal(statSync(fresh).mode & 0o7000, 0);
    // The test means something only if the system kept a special bit on
    // the target (a non-root user may lose setgid, never setuid).
    assert.ok(special !== 0, "chmod kept no special bit");
    noStray(dir);
  });
});
