// SPDX-License-Identifier: AGPL-3.0-or-later
// The page's side of the recovery worker: a question, a promise of its
// answer. Locking ends the worker, and with it every key it held.

import type { Answers, ExportStatus, WorkerReply, WorkerRequest } from "./messages.js";

type Question<T> = T extends unknown ? Omit<T, "id"> : never;
type Waiting = { resolve: (value: never) => void; reject: (error: Error) => void };

export class Engine {
  private worker: Worker;
  private nextId = 1;
  private waiting = new Map<number, Waiting>();
  onProgress: ((status: ExportStatus) => void) | null = null;

  constructor() {
    this.worker = this.start();
  }

  private start(): Worker {
    const worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
    worker.addEventListener("message", (event: MessageEvent<WorkerReply>) => {
      const reply = event.data;
      if (reply.id === null) {
        this.onProgress?.(reply.progress);
        return;
      }
      const waiting = this.waiting.get(reply.id);
      this.waiting.delete(reply.id);
      if (waiting === undefined) return;
      if (reply.ok) waiting.resolve(reply.value as never);
      else waiting.reject(new Error(reply.reason));
    });
    worker.addEventListener("error", (event) => this.fail(event.message || "the recovery engine stopped"));
    return worker;
  }

  private fail(reason: string): void {
    const waiting = [...this.waiting.values()];
    this.waiting.clear();
    for (const one of waiting) one.reject(new Error(reason));
  }

  ask<R extends Question<WorkerRequest>>(request: R): Promise<Answers[R["kind"]]> {
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      this.waiting.set(id, { resolve: resolve as (value: never) => void, reject });
      this.worker.postMessage({ id, ...request });
    });
  }

  /** Ends the worker with all it holds and starts an empty one. */
  restart(): void {
    this.worker.terminate();
    this.fail("locked");
    this.worker = this.start();
  }
}
