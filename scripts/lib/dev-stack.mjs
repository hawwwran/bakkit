// SPDX-License-Identifier: AGPL-3.0-or-later
// The development stack of a verification run (dev/compose.yaml), from
// outside: its containers, its database and its storage.

import { readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { MIB, run } from "./checks.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

export function devStack(project) {
  const base = ["compose", "-p", project, "-f", join(ROOT, "dev/compose.yaml")];

  async function compose(...args) {
    return (await run("docker", [...base, ...args], { maxBuffer: 64 * MIB })).stdout;
  }

  /** One query on the stack's database, its rows as the PHP helper prints them. */
  async function sql(query) {
    const script = await readFile(join(ROOT, "scripts/lib/dev-database.php"));
    const running = run("docker", [...base, "exec", "-T", "php", "php", "--", "query", query], { maxBuffer: 64 * MIB });
    running.child.stdin.end(script);
    return (await running).stdout.trim();
  }

  /** A shell command in the PHP container, where the storage is. */
  async function inStorage(script) {
    return (await compose("exec", "-T", "php", "sh", "-c", script)).trim();
  }

  /** Makes the account of `alias` claimable again, so that a check can run twice on one stack. */
  async function resetClaim(alias) {
    await compose("exec", "-T", "-w", "/srv/bakkit/server", "php", "php", "bin/admin.php", "reset-claim", alias.replaceAll("-", "_"), "--yes");
  }

  return { compose, sql, inStorage, resetClaim };
}
