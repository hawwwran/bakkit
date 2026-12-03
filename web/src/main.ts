// SPDX-License-Identifier: AGPL-3.0-or-later
// Page entry point. Until recovery exists it only proves that the worker and
// the WASM core load under the page's Content-Security-Policy.

import type { WorkerReply, WorkerRequest } from "./messages.js";

const status = document.getElementById("engine-status");
if (status === null) {
  throw new Error("engine-status element is missing");
}

// `data-engine` is what the automated browser check reads.
function show(state: "ready" | "failed", text: string): void {
  document.documentElement.dataset["engine"] = state;
  status!.textContent = text;
}

// `?measure=kdf` times the recovery key derivation on this device and puts
// the result in `data-kdf-ms` and `data-wasm-memory-bytes`.
const measureKdf = new URLSearchParams(location.search).get("measure") === "kdf";

function send(request: WorkerRequest): void {
  worker.postMessage(request);
}

const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
worker.addEventListener("message", (event: MessageEvent<WorkerReply>) => {
  const reply = event.data;
  if (reply.kind === "versions") {
    show("ready", `Recovery engine loaded: repository format ${reply.repositoryFormat}, API ${reply.api}.`);
    if (measureKdf) {
      send({ kind: "measure-kdf" });
    }
  } else if (reply.kind === "kdf-measured") {
    const milliseconds = Math.round(reply.millisecondsPerDerivation);
    document.documentElement.dataset["kdfMs"] = String(milliseconds);
    document.documentElement.dataset["wasmMemoryBytes"] = String(reply.wasmMemoryBytes);
    status!.textContent = `Unlocking with recovery words takes about ${milliseconds} ms on this device.`;
  } else {
    show("failed", `The recovery engine could not start: ${reply.reason}`);
  }
});
worker.addEventListener("error", (event) => {
  show("failed", `The recovery engine could not start: ${event.message}`);
});
send({ kind: "versions" });
