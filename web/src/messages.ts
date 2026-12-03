// SPDX-License-Identifier: AGPL-3.0-or-later
// Messages between the page and the recovery worker.

export type WorkerRequest = { kind: "versions" };

export type WorkerReply =
  | { kind: "versions"; repositoryFormat: number; api: number }
  | { kind: "failed"; reason: string };
