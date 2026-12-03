// SPDX-License-Identifier: AGPL-3.0-or-later
// Messages between the page and the recovery worker.

export type WorkerRequest = { kind: "versions" } | { kind: "measure-kdf" };

export type WorkerReply =
  | { kind: "versions"; repositoryFormat: number; api: number }
  | { kind: "kdf-measured"; millisecondsPerDerivation: number; wasmMemoryBytes: number }
  | { kind: "failed"; reason: string };
