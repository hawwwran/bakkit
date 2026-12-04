// SPDX-License-Identifier: AGPL-3.0-or-later
// Recovery worker: the only place that loads the Rust/WASM core and the only
// one that holds keys. Requests to the server are made here, synchronously,
// by the core itself; decryption and the making of archives run here too,
// off the page's thread.

import init, { Recovery, api_version, manage, recovery_kdf_round_trip, repository_format_version } from "./wasm/bakkit_wasm.js";
import type { Answers, ExportStatus, WorkerReply, WorkerRequest } from "./messages.js";

const ready = init();
let recovery: Recovery | null = null;
let cancelled = false;
// Lock stops a file that is being read too, so that its lease goes back.
let fileStopped = false;

function post(reply: WorkerReply): void {
  postMessage(reply);
}

function unlocked(): Recovery {
  if (recovery === null) throw new Error("Bakkit is locked.");
  return recovery;
}

// Lets the messages that arrived meanwhile be handled: a cancellation
// among them. A timer would wait four milliseconds each time.
function turn(): Promise<void> {
  return new Promise((resolve) => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => {
      // An open port is never collected, and an export takes thousands of turns.
      channel.port1.close();
      resolve();
    };
    channel.port2.postMessage(null);
  });
}

// What is put together in memory before it is handed to the browser's own
// store of blobs, which keeps large ones on disk.
const HELD_IN_MEMORY = 8 * 1024 * 1024;

class Gathered {
  private blob = new Blob([]);
  private parts: Uint8Array[] = [];
  private held = 0;

  add(bytes: Uint8Array): void {
    this.parts.push(bytes);
    this.held += bytes.length;
    if (this.held >= HELD_IN_MEMORY) this.settle();
  }

  private settle(type = ""): void {
    this.blob = new Blob([this.blob, ...(this.parts as BlobPart[])], { type });
    this.parts = [];
    this.held = 0;
  }

  whole(type: string): Blob {
    this.settle(type);
    return this.blob;
  }
}

async function exportArchive(request: Extract<WorkerRequest, { kind: "export" }>): Promise<Answers["export"]> {
  const core = unlocked();
  core.begin_export(JSON.stringify(request.selection), request.archiveBytes, request.archive, Date.now() / 1000);
  cancelled = false;
  let writable: FileSystemWritableFileStream | null = null;
  const gathered = new Gathered();
  let status: ExportStatus;
  let told = 0;
  try {
    writable = request.sink === null ? null : await request.sink.createWritable();
    for (;;) {
      const piece = cancelled ? core.stop_export("the export was cancelled") : core.export_step();
      const bytes = piece.take();
      const done = piece.done;
      status = JSON.parse(piece.status) as ExportStatus;
      piece.free();
      if (writable !== null) await writable.write(bytes as BufferSource);
      else gathered.add(bytes);
      if (done) break;
      if (Date.now() - told > 200) {
        told = Date.now();
        post({ id: null, progress: status });
      }
      await turn();
    }
    await writable?.close();
  } catch (error) {
    // The output could not be written, or the core threw: the lease goes
    // back and what was written is not an archive anybody should keep.
    try {
      core.stop_export("the export failed").free();
    } catch {
      // No export was running any more.
    }
    await writable?.abort().catch(() => undefined);
    throw error;
  }
  return { status, archive: writable === null ? gathered.whole("application/zip") : null };
}

async function file(request: Extract<WorkerRequest, { kind: "file" }>): Promise<Answers["file"]> {
  const core = unlocked();
  const described = JSON.parse(core.begin_file(request.versionId)) as { name: string; size: number };
  if (described.size > request.limit) {
    core.stop_file();
    throw new Error("This file is too large to download by itself here. Export it as an archive.");
  }
  const gathered = new Gathered();
  fileStopped = false;
  for (;;) {
    if (fileStopped) {
      core.stop_file();
      throw new Error("The download was stopped.");
    }
    const piece = core.file_step();
    const bytes = piece.take();
    const done = piece.done;
    const status = JSON.parse(piece.status) as { record_matches?: boolean };
    piece.free();
    if (done) {
      return {
        name: described.name,
        content: gathered.whole("application/octet-stream"),
        recordMatches: status.record_matches === true,
      };
    }
    gathered.add(bytes);
    await turn();
  }
}

async function answer(request: WorkerRequest): Promise<unknown> {
  const wasm = await ready;
  switch (request.kind) {
    case "versions":
      return { repositoryFormat: repository_format_version(), api: api_version() };
    case "measure-kdf": {
      const started = performance.now();
      if (!recovery_kdf_round_trip()) throw new Error("the recovery key derivation did not round-trip");
      // The round trip derives the key twice: once to seal, once to open.
      return {
        millisecondsPerDerivation: (performance.now() - started) / 2,
        wasmMemoryBytes: wasm.memory.buffer.byteLength,
      };
    }
    case "unlock": {
      recovery?.free();
      recovery = null;
      recovery = Recovery.unlock(request.server, request.alias, request.words);
      return JSON.parse(recovery.account());
    }
    case "catalog":
      return JSON.parse(unlocked().load_catalog());
    case "lifecycle":
      return JSON.parse(unlocked().lifecycle());
    case "plan":
      return JSON.parse(unlocked().plan_export(JSON.stringify(request.selection), request.archiveBytes));
    case "plan-index":
      return new Blob(
        [unlocked().plan_index(JSON.stringify(request.selection), request.archiveBytes, Date.now() / 1000)],
        { type: "application/json" },
      );
    case "export":
      return exportArchive(request);
    case "cancel":
      cancelled = true;
      return null;
    case "stop":
      cancelled = true;
      fileStopped = true;
      return null;
    case "file":
      return file(request);
    case "manage":
      return JSON.parse(manage(request.server, request.alias, request.words, JSON.stringify(request.action)));
    case "lock":
      recovery?.free();
      recovery = null;
      return null;
  }
}

addEventListener("message", (event: MessageEvent<WorkerRequest>) => {
  const request = event.data;
  answer(request).then(
    (value) => post({ id: request.id, ok: true, value }),
    (error: unknown) => post({ id: request.id, ok: false, reason: error instanceof Error ? error.message : String(error) }),
  );
});
