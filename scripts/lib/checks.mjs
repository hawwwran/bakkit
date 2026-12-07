// SPDX-License-Identifier: AGPL-3.0-or-later
/*
 * What the checks of scripts/browser-flows, scripts/hosting-checks and scripts/stress share:
 * assertions, synthetic files and their hashes, and the command line client
 * as a user runs it, with the recovery words on its input and nothing of the
 * user's in its environment.
 */
import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, createWriteStream } from "node:fs";
import { mkdir, readdir, stat, writeFile } from "node:fs/promises";
import { dirname, join, relative } from "node:path";
import { pipeline } from "node:stream/promises";
import { promisify } from "node:util";

export const run = promisify(execFile);
export const MIB = 1024 * 1024;

export function ensure(condition, message) {
  if (!condition) throw new Error(message);
}

/** JSON with the keys of every object in order: two objects that hold the same are the same text. */
export function canonical(value) {
  return JSON.stringify(value, (_, inner) =>
    inner !== null && typeof inner === "object" && !Array.isArray(inner)
      ? Object.fromEntries(Object.entries(inner).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
      : inner,
  );
}

export function same(actual, expected, what) {
  const [a, e] = [canonical(actual), canonical(expected)];
  ensure(a === e, `${what}: got ${a}, expected ${e}`);
}

export function log(text) {
  console.log(`  ${text}`);
}

export function sha256(file) {
  return new Promise((done, failed) => {
    const hash = createHash("sha256");
    createReadStream(file)
      .on("data", (chunk) => hash.update(chunk))
      .on("error", failed)
      .on("end", () => done(hash.digest("hex")));
  });
}

export function sha256Of(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

export async function write(account, path, content) {
  const file = join(account.source, path);
  await mkdir(dirname(file), { recursive: true });
  await writeFile(file, content);
}

/** A file of bytes that do not compress and are the same for the same seed. */
export async function writeLarge(account, path, bytes, seed) {
  const file = join(account.source, path);
  await mkdir(dirname(file), { recursive: true });
  const cipher = spawn("openssl", ["enc", "-aes-128-ctr", "-nosalt", "-pass", `pass:${seed}`, "-pbkdf2", "-iter", "1"], {
    stdio: ["pipe", "pipe", "ignore"],
  });
  const zeros = Buffer.alloc(MIB);
  const feed = (async () => {
    for (let left = bytes; left > 0; left -= zeros.length) {
      const block = left >= zeros.length ? zeros : zeros.subarray(0, left);
      if (!cipher.stdin.write(block)) await new Promise((drained) => cipher.stdin.once("drain", drained));
    }
    cipher.stdin.end();
  })();
  await Promise.all([feed, pipeline(cipher.stdout, createWriteStream(file))]);
  same((await stat(file)).size, bytes, `size of ${path}`);
}

/** SHA-256 of every regular file below a directory, by its path relative to it. */
export async function hashesBelow(directory) {
  const hashes = {};
  for (const entry of await readdir(directory, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile()) continue;
    const file = join(entry.parentPath, entry.name);
    hashes[relative(directory, file)] = await sha256(file);
  }
  return hashes;
}

/**
 * The command line client `binary` against the server at `base`. An
 * account is `{ alias, state, home, source, words }`.
 */
export function client(binary, base) {
  // The server refuses a limited request before its handler runs, and each
  // command changes something only with its last request: a command the
  // limit refused is run again once the minute of the limit is over.
  async function cli(account, command, args = [], options = {}) {
    for (let waits = 0; ; waits++) {
      try {
        return await once(account, command, args, options);
      } catch (error) {
        if (waits === 2 || !/\bRATE_LIMITED\b/.test(error.message)) throw error;
        log(`the server's rate limit refused bakkit ${command}: waiting a minute, as a user would`);
        await new Promise((wake) => setTimeout(wake, 61_000));
      }
    }
  }

  const once = (account, command, args, { withState = false, mayFail = false }) =>
    new Promise((done, failed) => {
      const all = [command, ...(withState ? ["--state", account.state] : []), "--allow-loopback-http", "--alias", account.alias, ...args];
      const child = spawn(binary, all, { env: { PATH: process.env.PATH, HOME: account.home }, stdio: ["pipe", "pipe", "pipe"] });
      let [out, err] = ["", ""];
      child.stdout.on("data", (chunk) => (out += chunk));
      child.stderr.on("data", (chunk) => (err += chunk));
      child.on("error", failed);
      child.on("close", (code) => {
        if (code === 0 || mayFail) done({ code, out, err });
        else failed(new Error(`bakkit ${command} ended with ${code}: ${err}${out}`));
      });
      child.stdin.end(account.words ?? "");
    });

  async function backUp(account, directory = account.source) {
    const done = await cli(account, "backup", [base, directory], { withState: true });
    return Number(/^last_commit_seq: (\d+)$/m.exec(done.out)?.[1]);
  }

  /** Every version as `bakkit history` lists it, oldest first. */
  async function history(account) {
    const listed = await cli(account, "history", [base]);
    return listed.out
      .split("\n")
      .filter((line) => line !== "")
      .map((line) => {
        const [seq, at, root, file, version, state, deadline, kind, size, path] = line.split("\t");
        return { seq: Number(seq), at, root, file, version, state, deadline, kind, size: Number(size), path };
      });
  }

  async function status(account) {
    const { out } = await cli(account, "status", [base]);
    return Object.fromEntries(out.split("\n").filter((line) => line.includes(": ")).map((line) => line.split(": ")));
  }

  return { cli, backUp, history, status };
}
