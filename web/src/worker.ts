// SPDX-License-Identifier: AGPL-3.0-or-later
// Recovery worker: the only place that loads the Rust/WASM core. Decryption
// and archive creation will run here, off the page's main thread.

import init, { api_version, repository_format_version } from "./wasm/bakkit_wasm.js";
import type { WorkerReply, WorkerRequest } from "./messages.js";

const ready = init();

function reply(message: WorkerReply): void {
  postMessage(message);
}

addEventListener("message", (event: MessageEvent<WorkerRequest>) => {
  if (event.data.kind !== "versions") {
    return;
  }
  ready.then(
    () => reply({ kind: "versions", repositoryFormat: repository_format_version(), api: api_version() }),
    (error: unknown) => reply({ kind: "failed", reason: String(error) }),
  );
});
