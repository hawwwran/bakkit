// SPDX-License-Identifier: AGPL-3.0-or-later
// Messages between the page and the recovery worker. The worker is the only
// place that holds keys; the page holds what it shows.

export type Selection =
  | { kind: "current" }
  | { kind: "history" }
  | { kind: "versions"; versions: string[] };

export type ManageAction =
  | { kind: "recall"; version_id: string }
  | { kind: "release"; version_id: string }
  | { kind: "schedule-closure"; deletion_protection_days: number }
  | { kind: "cancel-closure" };

export type WorkerRequest = { id: number } & (
  | { kind: "versions" }
  | { kind: "measure-kdf" }
  | { kind: "unlock"; server: string; alias: string; words: string }
  | { kind: "catalog" }
  | { kind: "lifecycle" }
  | { kind: "plan"; selection: Selection; archiveBytes: number }
  | { kind: "plan-index"; selection: Selection; archiveBytes: number }
  | {
      kind: "export";
      selection: Selection;
      archiveBytes: number;
      archive: number;
      /** Where a browser that can write a file as it goes writes it. */
      sink: FileSystemFileHandle | null;
    }
  | { kind: "cancel" }
  | { kind: "stop" }
  | { kind: "file"; versionId: string; limit: number }
  | { kind: "manage"; server: string; alias: string; words: string; action: ManageAction }
  | { kind: "lock" }
);

export type Version = {
  version_id: string;
  commit_seq: number;
  received_at: string;
  root_id: string;
  root: string;
  file_id: string;
  kind: "content" | "deleted" | "unreadable";
  content: { path: string; size: number; modified_ns: string; link: string | null } | null;
  state: "kept" | "pending" | "held" | "being-removed";
  reason: string | null;
  removal_not_before: number | null;
  current: boolean;
};

export type Lifecycle = {
  account_state: string;
  server_time: number;
  deletion_protection_days: number;
  closure: { scheduled_at: string; removal_not_before: number } | null;
  versions: { kept: number; pending: number; held: number; being_removed: number };
  stored_bytes: number;
  /** Null: the server sets no limit. */
  quota_bytes: number | null;
  removal_suspended: boolean;
  events: { kind: string; version_count: number; removal_not_before: number | null; at: number }[];
};

export type Plan = {
  files: number;
  bytes: number;
  left_out: number;
  archives: { files: number; bytes: number; first: string | null; last: string | null }[];
};

export type ExportReport = {
  files: number;
  bytes: number;
  failures: { path: string; reason: string }[];
  mismatched: string[];
  stopped: string | null;
  unprotected: boolean;
  left_out: number;
  complete: boolean;
};

export type ExportStatus = { items: number; of: number; written: number; report: ExportReport; index?: unknown };

export type Answers = {
  versions: { repositoryFormat: number; api: number };
  "measure-kdf": { millisecondsPerDerivation: number; wasmMemoryBytes: number };
  unlock: { alias: string; account_id: string; repository_id: string };
  catalog: { versions: Version[] };
  lifecycle: Lifecycle;
  plan: Plan;
  "plan-index": Blob;
  export: { status: ExportStatus; archive: Blob | null };
  cancel: null;
  stop: null;
  file: { name: string; content: Blob; recordMatches: boolean };
  manage: { state?: string; removal_not_before?: number | null };
  lock: null;
};

export type WorkerReply =
  | { id: number; ok: true; value: unknown }
  | { id: number; ok: false; reason: string }
  | { id: null; progress: ExportStatus };
