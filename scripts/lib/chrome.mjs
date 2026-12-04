// SPDX-License-Identifier: AGPL-3.0-or-later
/*
 * Drives headless Chrome with a fresh profile over the DevTools protocol:
 * Node's built-in fetch and WebSocket, no package.
 *
 * What a check does to the page it does as a user would: a click is a mouse
 * press at the element's place, text is typed into what has the focus. Only
 * such input counts as a user's gesture, which a download and a file picker
 * need, and only such a check says that the page can be used.
 *
 * Every request of the page and of its workers is recorded, with console
 * errors, uncaught exceptions and what the browser logs about a blocked
 * load.
 */
import { spawn } from "node:child_process";
import { mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const KEYS = {
  Tab: { key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 },
  Enter: { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" },
  Escape: { key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 },
  Space: { key: " ", code: "Space", windowsVirtualKeyCode: 32, text: " " },
};

export class Browser {
  /**
   * `downloads`: where downloads go, each under its GUID. `profiles`: where
   * the profile is made; what a page stores in its origin's own file system
   * lands there, so a check that writes much names a disk with room.
   */
  static async launch({ downloads = null, language = "en-US", profiles = tmpdir() } = {}) {
    const browser = new Browser();
    browser.profile = await mkdtemp(join(profiles, "bakkit-browser-"));
    browser.process = spawn(
      process.env.CHROME ?? "google-chrome",
      [
        "--headless=new",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-background-networking",
        "--disable-component-update",
        "--window-size=1280,900",
        `--lang=${language}`,
        `--user-data-dir=${browser.profile}`,
        "--remote-debugging-port=0",
        "about:blank",
      ],
      { stdio: "ignore", env: { ...process.env, LANGUAGE: language.replace("-", "_"), LC_ALL: "C.UTF-8" } },
    );
    const port = await browser.debuggingPort();
    const version = await (await fetch(`http://127.0.0.1:${port}/json/version`)).json();
    browser.socket = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      browser.socket.addEventListener("open", resolve);
      browser.socket.addEventListener("error", () => reject(new Error("cannot connect to Chrome")));
    });
    browser.socket.addEventListener("message", (event) => browser.receive(JSON.parse(event.data)));
    if (downloads !== null) {
      await browser.send("Browser.setDownloadBehavior", { behavior: "allowAndName", downloadPath: downloads, eventsEnabled: true });
    }
    browser.downloads = downloads;
    return browser;
  }

  constructor() {
    this.nextId = 1;
    this.calls = new Map();
    this.listeners = [];
    this.finished = [];
    this.begun = new Map();
  }

  async debuggingPort() {
    for (let attempt = 0; attempt < 100; attempt++) {
      try {
        const [port] = (await readFile(join(this.profile, "DevToolsActivePort"), "utf8")).split("\n");
        if (port) return Number(port);
      } catch {
        // Chrome has not written the file yet.
      }
      await sleep(100);
    }
    throw new Error("Chrome did not open a debugging port");
  }

  receive(message) {
    if (message.id !== undefined) {
      const call = this.calls.get(message.id);
      this.calls.delete(message.id);
      if (call === undefined) return;
      if (message.error) call.reject(new Error(`${call.method}: ${message.error.message}`));
      else call.resolve(message.result);
      return;
    }
    if (message.method === "Browser.downloadWillBegin") this.begun.set(message.params.guid, message.params.suggestedFilename);
    if (message.method === "Browser.downloadProgress" && message.params.state !== "inProgress") {
      this.finished.push({
        guid: message.params.guid,
        state: message.params.state,
        name: this.begun.get(message.params.guid) ?? "",
        path: this.downloads === null ? null : join(this.downloads, message.params.guid),
        bytes: message.params.totalBytes,
      });
    }
    for (const listener of this.listeners) listener(message);
  }

  send(method, params = {}, sessionId = undefined) {
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      this.calls.set(id, { resolve, reject, method });
      this.socket.send(JSON.stringify({ id, method, params, sessionId }));
    });
  }

  /** A new tab at `url`. `before` is a script that runs in it before the page's own. */
  async page(url, { before = null } = {}) {
    const { targetId } = await this.send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await this.send("Target.attachToTarget", { targetId, flatten: true });
    const page = new Page(this, sessionId);
    await page.prepare();
    if (before !== null) await page.send("Page.addScriptToEvaluateOnNewDocument", { source: before });
    await page.go(url);
    return page;
  }

  /** The next download that ends after `action` began, whatever its end. */
  async download(action, timeoutSeconds = 120) {
    const before = this.finished.length;
    await action();
    const deadline = Date.now() + timeoutSeconds * 1000;
    while (Date.now() < deadline) {
      if (this.finished.length > before) return this.finished[before];
      await sleep(100);
    }
    throw new Error("no download ended in time");
  }

  /** Memory of Chrome and everything it started, in bytes, each page counted once. */
  async memory() {
    const children = new Map();
    for (const entry of await readdir("/proc")) {
      if (!/^\d+$/.test(entry)) continue;
      try {
        const stat = await readFile(`/proc/${entry}/stat`, "utf8");
        const parent = Number(stat.slice(stat.lastIndexOf(")") + 2).split(" ")[1]);
        children.set(Number(entry), parent);
      } catch {
        // The process ended while it was looked at.
      }
    }
    const ours = new Set([this.process.pid]);
    for (let grew = true; grew; ) {
      grew = false;
      for (const [pid, parent] of children) {
        if (ours.has(parent) && !ours.has(pid)) {
          ours.add(pid);
          grew = true;
        }
      }
    }
    let kibibytes = 0;
    for (const pid of ours) {
      try {
        const rollup = await readFile(`/proc/${pid}/smaps_rollup`, "utf8");
        kibibytes += Number(/^Pss:\s+(\d+) kB/m.exec(rollup)?.[1] ?? 0);
      } catch {
        // Gone, or not ours to read.
      }
    }
    return kibibytes * 1024;
  }

  async close() {
    try {
      this.socket?.close();
    } catch {
      // Already closed.
    }
    this.process.kill();
    await sleep(300);
    await rm(this.profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
  }
}

// Requests are recorded for their addresses only. Left at its default,
// the browser keeps the bodies of the answers for the inspector, hundreds
// of megabytes of them during an export: memory no user's browser spends.
const UNBUFFERED = { maxTotalBufferSize: 0, maxResourceBufferSize: 0 };

export class Page {
  constructor(browser, sessionId) {
    this.browser = browser;
    this.sessionId = sessionId;
    /** Every request of the page and its workers: `{ url, method, worker }`. */
    this.requests = [];
    /** Uncaught exceptions, console errors and the browser's own complaints. */
    this.complaints = [];
    this.workers = new Set();
    /** How many workers have ended. */
    this.workersEnded = 0;
    browser.listeners.push((message) => this.receive(message));
  }

  send(method, params = {}, sessionId = this.sessionId) {
    return this.browser.send(method, params, sessionId);
  }

  async prepare() {
    for (const domain of ["Page", "Runtime", "Log"]) await this.send(`${domain}.enable`);
    await this.send("Network.enable", UNBUFFERED);
    // A worker waits until its requests are recorded too.
    await this.send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: true, flatten: true });
  }

  receive(message) {
    const { method, params, sessionId } = message;
    if (method === "Target.attachedToTarget" && sessionId === this.sessionId) {
      const worker = params.sessionId;
      this.workers.add(worker);
      this.send("Network.enable", UNBUFFERED, worker)
        .catch(() => undefined)
        .then(() => this.send("Runtime.enable", {}, worker))
        .catch(() => undefined)
        .then(() => this.send("Runtime.runIfWaitingForDebugger", {}, worker))
        .catch(() => undefined);
      return;
    }
    if (method === "Target.detachedFromTarget" && this.workers.delete(params.sessionId)) {
      this.workersEnded += 1;
      return;
    }
    const worker = this.workers.has(sessionId);
    if (sessionId !== this.sessionId && !worker) return;
    if (method === "Network.requestWillBeSent") {
      this.requests.push({ url: params.request.url, method: params.request.method, worker });
    } else if (method === "Runtime.exceptionThrown") {
      const details = params.exceptionDetails;
      this.complaints.push(`exception: ${details.exception?.description ?? details.text}`);
    } else if (method === "Runtime.consoleAPICalled" && (params.type === "error" || params.type === "assert")) {
      this.complaints.push(`console: ${params.args.map((arg) => arg.value ?? arg.description).join(" ")}`);
    } else if (method === "Log.entryAdded" && params.entry.level === "error") {
      this.complaints.push(`browser: ${params.entry.text} ${params.entry.url ?? ""}`);
    }
  }

  async go(url) {
    await this.send("Page.navigate", { url });
  }

  /** The value of an expression in the page. A promise is waited for. */
  async evaluate(expression, { userGesture = false } = {}) {
    const { result, exceptionDetails } = await this.send("Runtime.evaluate", {
      expression,
      returnByValue: true,
      awaitPromise: true,
      userGesture,
    });
    if (exceptionDetails) throw new Error(`in the page: ${exceptionDetails.exception?.description ?? exceptionDetails.text}`);
    return result.value;
  }

  /** Waits until an expression is truthy in the page and returns its value. */
  async until(expression, what = expression, timeoutSeconds = 30) {
    const deadline = Date.now() + timeoutSeconds * 1000;
    let last;
    while (Date.now() < deadline) {
      try {
        last = await this.evaluate(expression);
        if (last) return last;
      } catch (error) {
        last = error.message;
      }
      await sleep(100);
    }
    // What the page shows instead, for whoever reads the failure.
    const shows = await this.evaluate(`document.body.innerText.slice(0, 1200)`).catch(() => "(the page does not answer)");
    throw new Error(`waited ${timeoutSeconds} s in vain for: ${what} (last: ${JSON.stringify(last)})\n--- the page shows:\n${shows}\n---`);
  }

  async exists(selector) {
    return this.evaluate(`document.querySelector(${JSON.stringify(selector)}) !== null`);
  }

  async text(selector) {
    return this.evaluate(`document.querySelector(${JSON.stringify(selector)})?.textContent ?? null`);
  }

  async place(selector) {
    await this.until(`document.querySelector(${JSON.stringify(selector)}) !== null`, `element ${selector}`);
    return this.evaluate(`(() => {
      const element = document.querySelector(${JSON.stringify(selector)});
      element.scrollIntoView({ block: "center", inline: "center" });
      const box = element.getBoundingClientRect();
      return { x: box.left + box.width / 2, y: box.top + box.height / 2, disabled: element.disabled === true };
    })()`);
  }

  /** A mouse click at the middle of the element. */
  async click(selector) {
    const place = await this.place(selector);
    if (place.disabled) throw new Error(`${selector} is disabled`);
    const at = { x: place.x, y: place.y, button: "left", clickCount: 1 };
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: place.x, y: place.y });
    await this.send("Input.dispatchMouseEvent", { type: "mousePressed", ...at });
    await this.send("Input.dispatchMouseEvent", { type: "mouseReleased", ...at });
  }

  /** Clicks into the element and types. */
  async type(selector, text) {
    await this.click(selector);
    await this.send("Input.insertText", { text });
  }

  /** Types into whatever has the focus. */
  async typeHere(text) {
    await this.send("Input.insertText", { text });
  }

  async press(name) {
    const key = KEYS[name];
    if (key === undefined) throw new Error(`no key ${name}`);
    await this.send("Input.dispatchKeyEvent", { type: key.text ? "keyDown" : "rawKeyDown", ...key });
    await this.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
  }

  /** The size of the page's window in CSS pixels; `scale` 2 is a page zoomed to 200%. */
  async viewport(width, height, scale = 1) {
    await this.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: scale, mobile: false });
  }

  async screenshot(file, { dark = false, width = 1280, height = 900, scale = 1 } = {}) {
    await this.viewport(width, height, scale);
    await this.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });
    await sleep(150);
    const { data } = await this.send("Page.captureScreenshot", { format: "png" });
    await writeFile(file, Buffer.from(data, "base64"));
  }
}
