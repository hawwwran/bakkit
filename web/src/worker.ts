// SPDX-License-Identifier: AGPL-3.0-or-later
// Recovery worker: the only place that loads the Rust/WASM core. Decryption
// and archive creation will run here, off the page's main thread.

import init, { api_version, recovery_kdf_round_trip, repository_format_version } from "./wasm/bakkit_wasm.js";
import type { WorkerReply, WorkerRequest } from "./messages.js";

const ready = init();

function reply(message: WorkerReply): void {
  postMessage(message);
}

function measureKdf(wasmMemory: WebAssembly.Memory): WorkerReply {
  const started = performance.now();
  if (!recovery_kdf_round_trip()) {
    return { kind: "failed", reason: "the recovery key derivation did not round-trip" };
  }
  // The round trip derives the key twice: once to seal, once to open.
  return {
    kind: "kdf-measured",
    millisecondsPerDerivation: (performance.now() - started) / 2,
    wasmMemoryBytes: wasmMemory.buffer.byteLength,
  };
}

addEventListener("message", (event: MessageEvent<WorkerRequest>) => {
  const request = event.data;
  ready.then(
    (wasm) => {
      if (request.kind === "versions") {
        reply({ kind: "versions", repositoryFormat: repository_format_version(), api: api_version() });
      } else {
        reply(measureKdf(wasm.memory));
      }
    },
    (error: unknown) => reply({ kind: "failed", reason: String(error) }),
  );
});
