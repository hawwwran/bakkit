// SPDX-License-Identifier: AGPL-3.0-or-later
// The recovery page (ADR 0013). It holds what it shows: names, sizes and
// states. Keys live in the worker only, and locking ends the worker.
//
// Nothing is written to the URL, to localStorage or to sessionStorage, and
// nothing is read from them but the two switches below.

import { add, button, clear, el, field, need } from "./dom.js";
import { Engine } from "./engine.js";
import { bytes, fileName, modified, received, shown, utc } from "./format.js";
import type { Answers, ExportReport, ExportStatus, Lifecycle, ManageAction, Plan, Selection, Version } from "./messages.js";
import { lang, t } from "./text.js";

declare global {
  interface Window {
    showSaveFilePicker?: (options?: {
      suggestedName?: string;
      types?: { description?: string; accept: Record<string, string[]> }[];
    }) => Promise<FileSystemFileHandle>;
  }
}

type Page = "files" | "history" | "pending" | "exports" | "account";
type Tone = "good" | "bad" | "plain";
type ArchiveStatus = "todo" | "running" | "saved" | "problems" | "cancelled" | "failed";

type ExportView = {
  what: "selected" | "current" | "history";
  how: "stream" | "archives";
  plan: Plan | null;
  /** What the plan was made for: the choice may move on, the plan does not. */
  selection: Selection | null;
  archiveBytes: number;
  streamed: boolean;
  archives: { status: ArchiveStatus; report: ExportReport | null; reason: string | null }[];
  running: number | null;
  cancelling: boolean;
  progress: ExportStatus | null;
};

type Unlocked = {
  alias: string;
  account: Answers["unlock"];
  versions: Version[];
  lifecycle: Lifecycle;
  selected: Set<string>;
  page: Page;
  notice: { text: string; tone: Tone } | null;
  historyFilter: string;
  historyShown: number;
  historyOpen: string | null;
  /** Folders and files the user has opened: a page drawn again shows them open. */
  opened: Set<string>;
  exports: ExportView;
};

const ARCHIVE_BYTES = 256 * 1024 * 1024;
// A file downloaded by itself is held whole by the browser before it is saved.
const SINGLE_FILE_BYTES = 256 * 1024 * 1024;
// A preview is of a file the browser holds whole; of a text, its beginning is shown.
const PREVIEW_BYTES = 8 * 1024 * 1024;
const PREVIEW_TEXT_BYTES = 64 * 1024;
const HANDED_OVER_MS = 60_000;
const HISTORY_STEP = 100;
const LOCK_AFTER_SECONDS = 15 * 60;

const root = document.documentElement;
const view = need("view");
const nav = need("nav");
const who = need("who");
const engineStatus = need("engine-status");
const live = need("live");
const dialog = need<HTMLDialogElement>("dialog");

const query = new URLSearchParams(location.search);
// Without its query and the page's name: where the API of this server is.
const server = new URL(".", location.origin + location.pathname).href.replace(/\/$/, "");
// `?lock-after=<seconds>` can only shorten the wait.
const askedLock = Number(query.get("lock-after"));
const lockAfterSeconds = askedLock >= 1 && askedLock < LOCK_AFTER_SECONDS ? askedLock : LOCK_AFTER_SECONDS;

root.lang = lang;
document.title = t.product;

const engine = new Engine();
let session: Unlocked | null = null;
// Lock waits for busy work; the idle timer and the button must not start it again meanwhile.
let locking = false;
let lockNote: string | null = null;
let lastActivity = Date.now();
let exporting: Promise<void> | null = null;
let readingFile = false;
let fileRead: Promise<void> | null = null;
const handedOver: string[] = [];

function why(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function say(text: string): void {
  live.textContent = text;
}

function note(text: string, tone: Tone): void {
  if (session === null) return;
  session.notice = { text, tone };
  say(text);
  render();
}

function forget(url: string): void {
  URL.revokeObjectURL(url);
  const at = handedOver.indexOf(url);
  if (at >= 0) handedOver.splice(at, 1);
}

function save(name: string, blob: Blob): void {
  const url = URL.createObjectURL(blob);
  handedOver.push(url);
  const link = el("a", { href: url, download: fileName(name), hidden: true });
  document.body.appendChild(link);
  link.click();
  link.remove();
  // The browser has the blob once the download has begun. Kept longer,
  // every archive of a long export would stay in the browser's store.
  setTimeout(() => forget(url), HANDED_OVER_MS);
}

function freshExports(): ExportView {
  return {
    what: "current",
    how: window.showSaveFilePicker === undefined ? "archives" : "stream",
    plan: null,
    selection: null,
    archiveBytes: ARCHIVE_BYTES,
    streamed: false,
    archives: [],
    running: null,
    cancelling: false,
    progress: null,
  };
}

function closing(unlocked: Unlocked): boolean {
  return unlocked.lifecycle.account_state === "closure_pending";
}

function fileKey(version: Version): string {
  return `${version.root_id}/${version.file_id}`;
}

/** The newest path each file is known under, for versions that carry none. */
function knownPaths(versions: Version[]): Map<string, string> {
  const paths = new Map<string, string>();
  for (const version of versions) {
    if (version.content !== null) paths.set(fileKey(version), version.content.path);
  }
  return paths;
}

function pathOf(version: Version, paths: Map<string, string>): string {
  return `${version.root}/${version.content?.path ?? paths.get(fileKey(version)) ?? t.unknownPath}`;
}

function stateText(version: Version): string {
  switch (version.state) {
    case "kept":
      return t.stateKept;
    case "pending":
      return version.removal_not_before === null ? t.statePending("?") : t.statePending(utc(version.removal_not_before));
    case "held":
      return t.stateHeld;
    case "being-removed":
      return t.stateBeingRemoved;
  }
}

function go(page: Page): void {
  if (session === null) return;
  session.page = page;
  session.notice = null;
  render();
  view.focus();
}

/** How to find again, in a page drawn anew, the control that had the focus. */
function focusKey(): string | null {
  const focused = document.activeElement;
  if (!(focused instanceof HTMLElement) || focused === document.body || dialog.contains(focused)) return null;
  if (focused.id !== "") return `#${CSS.escape(focused.id)}`;
  for (const name of ["data-nav", "data-save", "data-download", "data-preview", "data-hold", "data-version", "data-folder", "data-history"]) {
    const value = focused.getAttribute(name);
    if (value !== null) return `[${name}="${CSS.escape(value)}"]`;
  }
  return null;
}

// Drawing the page anew must not throw a keyboard's user back to its top:
// the focus returns to the control it was on, or to the page's content.
function render(): void {
  const key = focusKey();
  const hadFocus = document.activeElement !== document.body;
  draw();
  if (dialog.open) return;
  const again = key === null ? null : document.querySelector(key);
  if (again instanceof HTMLElement && !(again instanceof HTMLButtonElement && again.disabled)) again.focus();
  else if (hadFocus && session !== null) view.focus();
}

function draw(): void {
  clear(view);
  clear(nav);
  root.dataset["state"] = session === null ? "locked" : "unlocked";
  if (session === null) {
    delete root.dataset["page"];
    nav.hidden = true;
    who.textContent = "";
    view.appendChild(unlockView());
    return;
  }
  const unlocked = session;
  root.dataset["page"] = unlocked.page;
  who.textContent = unlocked.alias === "" ? server : unlocked.alias;
  nav.hidden = false;
  nav.setAttribute("aria-label", t.nav.label);
  for (const page of ["files", "history", "pending", "exports", "account"] as const) {
    const open = (): void => {
      // From the navigation History is of every file, not of the one last asked about.
      if (page === "history") unlocked.historyOpen = null;
      go(page);
    };
    nav.appendChild(button(t.nav[page], open, { "data-nav": page, "aria-current": page === unlocked.page && "page" }));
  }
  nav.appendChild(button(t.nav.reload, () => void reload(unlocked), { "data-nav": "reload", class: "quiet" }));
  nav.appendChild(button(t.nav.lock, () => void lock(t.lockedByYou), { "data-nav": "lock", class: "quiet" }));

  if (closing(unlocked) && unlocked.lifecycle.closure !== null) {
    view.appendChild(
      el("p", { class: "banner warning", role: "status", id: "closure-banner" }, t.closureBanner(utc(unlocked.lifecycle.closure.removal_not_before))),
    );
  }
  if (unlocked.lifecycle.removal_suspended) {
    view.appendChild(el("p", { class: "banner warning", role: "status" }, t.removalSuspended));
  }
  if (unlocked.notice !== null) {
    view.appendChild(el("p", { class: `banner ${unlocked.notice.tone}`, role: "status", id: "notice" }, unlocked.notice.text));
  }
  const pages: Record<Page, (unlocked: Unlocked) => HTMLElement> = {
    files: filesView,
    history: historyView,
    pending: pendingView,
    exports: exportsView,
    account: accountView,
  };
  view.appendChild(pages[unlocked.page](unlocked));
}

// Unlocking and locking

function unlockView(): HTMLElement {
  // Not required: a server with one account has it under the empty name.
  const alias = el("input", { id: "alias", type: "text", autocomplete: "off", autocapitalize: "none", spellcheck: "false" });
  const words = el("textarea", { id: "words", rows: "4", autocomplete: "off", autocapitalize: "none", spellcheck: "false", required: true });
  const submit = el("button", { type: "submit", class: "primary", id: "unlock" }, t.unlock);
  const progress = el("p", { class: "hint", role: "status" });
  const error = el("p", { class: "error", role: "alert", id: "unlock-error" });
  const form = el("form", { class: "stack" }, field(t.alias, alias, t.aliasHint), field(t.words, words, t.wordsHint), submit, progress, error);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    void unlock(alias.value.trim(), words, submit, progress, error);
  });
  return el(
    "section",
    { class: "card narrow" },
    el("h1", {}, t.unlockTitle),
    lockNote === null ? null : el("p", { class: "banner plain", role: "status", id: "lock-note" }, lockNote),
    el("p", {}, t.serverIs, el("strong", {}, server)),
    form,
  );
}

async function unlock(
  alias: string,
  wordsField: HTMLTextAreaElement,
  submit: HTMLButtonElement,
  progress: HTMLElement,
  error: HTMLElement,
): Promise<void> {
  submit.disabled = true;
  error.textContent = "";
  progress.textContent = t.unlocking;
  try {
    const account = await engine.ask({ kind: "unlock", server, alias, words: wordsField.value });
    wordsField.value = "";
    progress.textContent = t.readingList;
    const catalog = await engine.ask({ kind: "catalog" });
    const lifecycle = await engine.ask({ kind: "lifecycle" });
    session = {
      alias,
      account,
      versions: catalog.versions,
      lifecycle,
      selected: new Set(),
      page: "files",
      notice: null,
      historyFilter: "",
      historyShown: HISTORY_STEP,
      historyOpen: null,
      opened: new Set(),
      exports: freshExports(),
    };
    lockNote = null;
    lastActivity = Date.now();
    render();
    view.focus();
  } catch (failure) {
    // Whatever the worker came to hold on the way is dropped with it.
    engine.restart();
    progress.textContent = "";
    error.textContent = t.unlockFailed(why(failure));
    submit.disabled = false;
  }
}

async function lock(reason: string): Promise<void> {
  if (session === null || locking) return;
  locking = true;
  try {
    const busy = [exporting, readingFile ? fileRead : null].filter((work) => work !== null);
    if (busy.length > 0) {
      // What an export gathered so far is thrown away, not saved.
      if (session.exports.running !== null) session.exports.cancelling = true;
      // Asked to stop first, so that the read leases go back to the server;
      // the keys do not wait for it longer than this.
      void engine.ask({ kind: "stop" }).catch(() => undefined);
      await Promise.race([Promise.allSettled(busy), new Promise((resolve) => setTimeout(resolve, 3000))]);
    }
    engine.restart();
    session = null;
    lockNote = reason;
    for (const url of handedOver.splice(0)) URL.revokeObjectURL(url);
    if (dialog.open) dialog.close();
    clear(dialog);
    say(reason);
    render();
  } finally {
    locking = false;
  }
}

/** A change to the account waits for a running export: its plan is of the list as it was. */
function exportInTheWay(): boolean {
  if (exporting === null) return false;
  note(t.busyExporting, "plain");
  return true;
}

async function reload(unlocked: Unlocked, notice: { text: string; tone: Tone } | null = null): Promise<void> {
  if (exportInTheWay()) return;
  // A plan is of the list it was made from, and the engine cuts every
  // archive from the list it holds: once that list is asked for again, the
  // plan on the page is not to be used, whatever comes of the rest.
  unlocked.exports = { ...freshExports(), what: unlocked.exports.what, how: unlocked.exports.how };
  try {
    const catalog = await engine.ask({ kind: "catalog" });
    if (session !== unlocked) return;
    unlocked.versions = catalog.versions;
    const there = new Set(catalog.versions.map((version) => version.version_id));
    unlocked.selected = new Set([...unlocked.selected].filter((id) => there.has(id)));
    const lifecycle = await engine.ask({ kind: "lifecycle" });
    if (session !== unlocked) return;
    unlocked.lifecycle = lifecycle;
    unlocked.notice = notice;
  } catch (failure) {
    if (session !== unlocked) return;
    unlocked.notice = { text: t.reloadFailed(why(failure)), tone: "bad" };
  }
  if (unlocked.notice !== null) say(unlocked.notice.text);
  render();
}

for (const kind of ["pointerdown", "keydown", "wheel", "touchstart"] as const) {
  addEventListener(kind, () => (lastActivity = Date.now()), { passive: true, capture: true });
}
setInterval(() => {
  if (session === null) return;
  if (exporting !== null) lastActivity = Date.now();
  if (Date.now() - lastActivity >= lockAfterSeconds * 1000) void lock(t.lockedIdle(lockAfterSeconds));
}, 1000);

// Files

type Folder = { folders: Map<string, Folder>; files: { name: string; version: Version }[] };

function emptyFolder(): Folder {
  return { folders: new Map(), files: [] };
}

function within(folders: Map<string, Folder>, name: string): Folder {
  let folder = folders.get(name);
  if (folder === undefined) {
    folder = emptyFolder();
    folders.set(name, folder);
  }
  return folder;
}

function selectionBar(unlocked: Unlocked, selectable: string[]): HTMLElement {
  const count = el("span", { id: "selected-count", role: "status" }, t.selectedCount(unlocked.selected.size));
  return el(
    "div",
    { class: "bar" },
    count,
    button(t.selectAll, () => {
      for (const id of selectable) unlocked.selected.add(id);
      render();
    }),
    button(t.clearSelection, () => {
      unlocked.selected.clear();
      render();
    }),
    button(
      t.exportSelected,
      () => {
        if (exportInTheWay()) return;
        unlocked.exports = { ...freshExports(), what: "selected", how: unlocked.exports.how };
        go("exports");
      },
      { class: "primary", id: "export-selected", disabled: unlocked.selected.size === 0 },
    ),
  );
}

function pick(unlocked: Unlocked, version: Version, labelled: string): HTMLInputElement {
  const box = el("input", { type: "checkbox", "data-version": version.version_id, "aria-label": labelled });
  box.checked = unlocked.selected.has(version.version_id);
  box.addEventListener("change", () => {
    if (box.checked) unlocked.selected.add(version.version_id);
    else unlocked.selected.delete(version.version_id);
    // The folders' ticks and the count follow.
    render();
  });
  return box;
}

function downloadButton(unlocked: Unlocked, version: Version, name: string): HTMLButtonElement {
  const made = button(t.download, () => void download(unlocked, version, name, made), { "data-download": version.version_id });
  return made;
}

function readFile(version: Version, limit: number): Promise<Answers["file"]> {
  const asked = engine.ask({ kind: "file", versionId: version.version_id, limit });
  fileRead = asked.then(
    () => undefined,
    () => undefined,
  );
  return asked;
}

/** The engine reads one file at a time; a second press says so instead of failing. */
function fileInTheWay(): boolean {
  if (readingFile) {
    note(t.busyReading, "plain");
    return true;
  }
  readingFile = true;
  return false;
}

function previewButton(unlocked: Unlocked, version: Version, name: string): HTMLButtonElement {
  const made = button(t.preview, () => void preview(unlocked, version, name, made), { "data-preview": version.version_id });
  return made;
}

// Only what is a picture by its first bytes is shown as one. An SVG is
// text, and is shown as text: it could carry a script.
function rasterType(head: Uint8Array): string | null {
  const has = (bytes: number[], at = 0): boolean => bytes.every((byte, index) => head[at + index] === byte);
  if (has([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])) return "image/png";
  if (has([0xff, 0xd8, 0xff])) return "image/jpeg";
  if (has([0x47, 0x49, 0x46, 0x38])) return "image/gif";
  if (has([0x52, 0x49, 0x46, 0x46]) && has([0x57, 0x45, 0x42, 0x50], 8)) return "image/webp";
  return null;
}

async function preview(unlocked: Unlocked, version: Version, name: string, pressed: HTMLButtonElement): Promise<void> {
  if ((version.content?.size ?? 0) > PREVIEW_BYTES) {
    note(t.previewTooLarge(bytes(PREVIEW_BYTES)), "plain");
    return;
  }
  if (fileInTheWay()) return;
  pressed.disabled = true;
  say(t.downloading(shown(name)));
  try {
    const file = await readFile(version, PREVIEW_BYTES);
    // Read; what follows only shows it.
    readingFile = false;
    if (session !== unlocked) return;
    const head = new Uint8Array(await file.content.slice(0, PREVIEW_TEXT_BYTES).arrayBuffer());
    const type = rasterType(head);
    let body: HTMLElement;
    let picture: string | null = null;
    if (type !== null) {
      picture = URL.createObjectURL(new Blob([file.content], { type }));
      handedOver.push(picture);
      body = el("img", { src: picture, alt: shown(name), class: "preview", id: "preview-image" });
    } else if (head.includes(0)) {
      body = el("p", { id: "preview-none" }, t.noPreview);
    } else {
      const text = new TextDecoder("utf-8", { fatal: false }).decode(head);
      body = el("pre", { class: "preview", id: "preview-text", tabindex: "0" }, text);
      if (file.content.size > head.length) body = el("div", {}, body, el("p", { class: "hint" }, t.previewCut(bytes(PREVIEW_TEXT_BYTES))));
    }
    pressed.disabled = false;
    await ask({
      title: shown(name),
      body: [body, ...(file.recordMatches ? [] : [el("p", { class: "banner bad" }, t.recordMismatch(shown(name)))])],
      confirm: t.close,
      onlyClose: true,
    });
    if (picture !== null) forget(picture);
  } catch (failure) {
    pressed.disabled = false;
    if (session === unlocked) note(t.downloadFailed(shown(name), why(failure)), "bad");
  } finally {
    readingFile = false;
  }
}

async function download(unlocked: Unlocked, version: Version, name: string, pressed: HTMLButtonElement): Promise<void> {
  if ((version.content?.size ?? 0) > SINGLE_FILE_BYTES) {
    note(t.tooLarge(bytes(SINGLE_FILE_BYTES)), "bad");
    return;
  }
  if (fileInTheWay()) return;
  pressed.disabled = true;
  say(t.downloading(shown(name)));
  try {
    const file = await readFile(version, SINGLE_FILE_BYTES);
    if (session !== unlocked) return;
    save(file.name, file.content);
    if (file.recordMatches) note(t.downloaded(shown(name)), "good");
    else note(t.recordMismatch(shown(name)), "bad");
  } catch (failure) {
    if (session === unlocked) note(t.downloadFailed(shown(name), why(failure)), "bad");
  } finally {
    readingFile = false;
  }
}

function fileRow(unlocked: Unlocked, name: string, version: Version): HTMLElement {
  const content = version.content;
  const full = content?.path ?? name;
  const row = el("li", { class: "row" });
  add(
    row,
    el("label", { class: "pick" }, pick(unlocked, version, shown(full)), el("span", { class: "name", title: full }, shown(name))),
  );
  if (content !== null) {
    add(
      row,
      el("span", { class: "meta" }, content.link === null ? `${bytes(content.size)} · ${modified(content.modified_ns)}` : t.linkTo(shown(content.link))),
      content.link === null ? previewButton(unlocked, version, name) : null,
      content.link === null ? downloadButton(unlocked, version, name) : null,
    );
  }
  add(
    row,
    button(
      t.showHistory,
      () => {
        unlocked.historyOpen = fileKey(version);
        unlocked.historyFilter = "";
        go("history");
      },
      { "data-history": version.version_id },
    ),
  );
  return row;
}

/** Fills `details` when it is first opened, and opens it at once if the user had it open. */
function keepOpen(unlocked: Unlocked, details: HTMLDetailsElement, key: string, content: () => HTMLElement): void {
  const fill = (): void => {
    if (details.open && details.childElementCount === 1) details.appendChild(content());
  };
  details.addEventListener("toggle", () => {
    if (details.open) unlocked.opened.add(key);
    else unlocked.opened.delete(key);
    fill();
  });
  if (unlocked.opened.has(key)) {
    details.open = true;
    fill();
  }
}

// A folder's rows are made when it is first opened: an account of a
// hundred thousand files does not become a hundred thousand elements.
function versionsBelow(folder: Folder, into: string[] = []): string[] {
  for (const file of folder.files) into.push(file.version.version_id);
  for (const inner of folder.folders.values()) versionsBelow(inner, into);
  return into;
}

/** A tick for everything in a folder: set when all of it is selected, half set when some is. */
function pickFolder(unlocked: Unlocked, folder: Folder, path: string, name: string): HTMLInputElement {
  const below = versionsBelow(folder);
  const chosen = below.filter((id) => unlocked.selected.has(id)).length;
  const box = el("input", { type: "checkbox", "data-folder": path, "aria-label": t.selectFolder(shown(name)) });
  box.checked = below.length > 0 && chosen === below.length;
  box.indeterminate = chosen > 0 && chosen < below.length;
  box.addEventListener("change", () => {
    for (const id of below) {
      if (box.checked) unlocked.selected.add(id);
      else unlocked.selected.delete(id);
    }
    render();
  });
  return box;
}

function folderList(unlocked: Unlocked, folder: Folder, path: string): HTMLElement {
  const list = el("ul", { class: "tree" });
  for (const [name, inner] of [...folder.folders].sort(([a], [b]) => a.localeCompare(b))) {
    const details = el("details", {}, el("summary", { title: name }, shown(name)));
    keepOpen(unlocked, details, `${path}/${name}`, () => folderList(unlocked, inner, `${path}/${name}`));
    list.appendChild(el("li", { class: "folder" }, pickFolder(unlocked, inner, `${path}/${name}`, name), details));
  }
  for (const file of folder.files.sort((a, b) => a.name.localeCompare(b.name))) {
    list.appendChild(fileRow(unlocked, file.name, file.version));
  }
  return list;
}

function filesView(unlocked: Unlocked): HTMLElement {
  const roots = new Map<string, Folder>();
  const current = unlocked.versions.filter((version) => version.current && version.content !== null);
  for (const version of current) {
    const parts = version.content!.path.split("/");
    const name = parts.pop() ?? "";
    let folder = within(roots, version.root);
    for (const part of parts) folder = within(folder.folders, part);
    folder.files.push({ name, version });
  }
  const section = el("section", {}, el("h1", {}, t.filesTitle));
  const unreadable = unlocked.versions.filter((version) => version.current && version.kind === "unreadable").length;
  if (unreadable > 0) section.appendChild(el("p", { class: "banner bad", role: "status" }, t.unreadable(unreadable)));
  if (current.length === 0) {
    section.appendChild(el("p", {}, t.noFiles));
    return section;
  }
  section.appendChild(selectionBar(unlocked, current.map((version) => version.version_id)));
  for (const [name, folder] of [...roots].sort(([a], [b]) => a.localeCompare(b))) {
    section.appendChild(el(
        "div",
        { class: "card", "data-root": name },
        el("h2", { class: "pick" }, pickFolder(unlocked, folder, name, name), el("span", {}, name)),
        folderList(unlocked, folder, name),
      ));
  }
  return section;
}

// History

function versionTable(unlocked: Unlocked, versions: Version[]): HTMLElement {
  const body = el("tbody");
  for (const version of [...versions].reverse()) {
    const content = version.content;
    const labelled = `v${version.commit_seq}`;
    const state =
      version.kind === "deleted" ? t.deletedRecord : version.kind === "unreadable" ? t.unreadableRecord : stateText(version);
    const readable = content !== null && version.state !== "being-removed";
    body.appendChild(
      el(
        "tr",
        { "data-version-row": version.version_id },
        el("td", {}, readable ? pick(unlocked, version, `${t.colSelect} ${labelled}`) : null),
        el("td", {}, received(version.received_at)),
        el("td", {}, labelled, version.current ? el("span", { class: "tag" }, t.currentTag) : null),
        el("td", { class: "number" }, content === null ? "" : content.link === null ? bytes(content.size) : t.linkTo(shown(content.link))),
        el("td", { "data-state": version.kind === "content" ? version.state : version.kind }, state),
        el(
          "td",
          { class: "actions" },
          readable && content.link === null ? previewButton(unlocked, version, content.path.split("/").pop() ?? "") : null,
          readable && content.link === null ? downloadButton(unlocked, version, content.path.split("/").pop() ?? "") : null,
        ),
      ),
    );
  }
  return el(
    "table",
    {},
    el("thead", {}, el("tr", {}, ...[t.colSelect, t.colReceived, t.colVersion, t.colSize, t.colState, ""].map((head) => el("th", { scope: "col" }, head)))),
    body,
  );
}

function historyView(unlocked: Unlocked): HTMLElement {
  const paths = knownPaths(unlocked.versions);
  const files = new Map<string, Version[]>();
  for (const version of unlocked.versions) {
    const key = fileKey(version);
    const versions = files.get(key);
    if (versions === undefined) files.set(key, [version]);
    else versions.push(version);
  }
  const filter = el("input", { type: "search", id: "history-filter", value: unlocked.historyFilter });
  filter.addEventListener("change", () => {
    unlocked.historyFilter = filter.value;
    unlocked.historyShown = HISTORY_STEP;
    unlocked.historyOpen = null;
    render();
  });
  const section = el("section", {}, el("h1", {}, t.historyTitle), el("p", {}, t.historyIntro), field(t.filter, filter));
  const wanted = unlocked.historyFilter.toLowerCase();
  const listed = [...files]
    .map(([key, versions]) => ({ key, versions, path: pathOf(versions[versions.length - 1]!, paths) }))
    .filter((file) => (unlocked.historyOpen !== null ? file.key === unlocked.historyOpen : file.path.toLowerCase().includes(wanted)))
    .sort((a, b) => a.path.localeCompare(b.path));
  if (listed.length === 0) {
    section.appendChild(el("p", {}, t.noMatch));
    return section;
  }
  section.appendChild(
    selectionBar(
      unlocked,
      listed.flatMap((file) =>
        file.versions.filter((version) => version.content !== null && version.state !== "being-removed").map((version) => version.version_id),
      ),
    ),
  );
  for (const file of listed.slice(0, unlocked.historyShown)) {
    const latest = file.versions[file.versions.length - 1]!.kind;
    const deleted = latest === "deleted";
    const details = el(
      "details",
      { class: "card", "data-file": file.key },
      el(
        "summary",
        { title: file.path },
        el("span", { class: "name" }, shown(file.path)),
        deleted ? el("span", { class: "tag" }, t.deletedTag) : null,
        latest === "unreadable" ? el("span", { class: "tag" }, t.unreadableTag) : null,
        el("span", { class: "meta" }, t.versionsCount(file.versions.length)),
      ),
    );
    if (listed.length === 1) unlocked.opened.add(`history ${file.key}`);
    keepOpen(unlocked, details, `history ${file.key}`, () => versionTable(unlocked, file.versions));
    section.appendChild(details);
  }
  if (listed.length > unlocked.historyShown) {
    section.appendChild(
      button(t.showMore(listed.length - unlocked.historyShown), () => {
        unlocked.historyShown += HISTORY_STEP;
        render();
      }),
    );
  }
  return section;
}

// Changes to the account: each takes the recovery words again.

function ask(options: {
  title: string;
  body: (Node | string)[];
  confirm: string;
  danger?: boolean;
  acknowledge?: string;
  /** With it, the dialog asks for the words and hands them over. */
  withWords?: (words: string) => Promise<void>;
  /** Nothing to decide: one button, which closes. */
  onlyClose?: boolean;
}): Promise<boolean> {
  return new Promise((resolve) => {
    clear(dialog);
    const words = el("textarea", { id: "dialog-words", rows: "4", autocomplete: "off", autocapitalize: "none", spellcheck: "false", required: true });
    const acknowledged = el("input", { type: "checkbox", id: "dialog-acknowledge", required: true });
    const confirm = el("button", { type: "submit", class: options.danger === true ? "danger" : "primary", id: "dialog-confirm" }, options.confirm);
    const cancel = button(t.cancel, () => finish(false), { id: "dialog-cancel" });
    const progress = el("p", { class: "hint", role: "status" });
    const error = el("p", { class: "error", role: "alert", id: "dialog-error" });
    const form = el(
      "form",
      { class: "stack" },
      el("h2", { id: "dialog-title" }, options.title),
      ...options.body.map((part) => (typeof part === "string" ? el("p", {}, part) : part)),
      options.withWords === undefined ? null : field(t.wordsAgain, words, t.wordsAgainHint),
      options.acknowledge === undefined ? null : el("label", { class: "pick" }, acknowledged, el("span", {}, options.acknowledge)),
      el("div", { class: "bar end" }, options.onlyClose === true ? null : cancel, confirm),
      progress,
      error,
    );
    let busy = false;
    let settled = false;
    const finish = (done: boolean): void => {
      if (busy || settled) return;
      settled = true;
      words.value = "";
      if (dialog.open) dialog.close();
      clear(dialog);
      resolve(done);
    };
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      if (options.withWords === undefined) {
        finish(true);
        return;
      }
      busy = true;
      confirm.disabled = cancel.disabled = true;
      error.textContent = "";
      progress.textContent = t.working;
      options.withWords(words.value).then(
        () => {
          busy = false;
          finish(true);
        },
        (failure: unknown) => {
          busy = false;
          confirm.disabled = cancel.disabled = false;
          progress.textContent = "";
          error.textContent = t.failed(why(failure));
        },
      );
    });
    dialog.oncancel = (event) => {
      event.preventDefault();
      finish(false);
    };
    // Closed from outside: by locking. The close event of the dialog shown
    // before this one arrives late and finds this one open.
    dialog.onclose = () => {
      if (dialog.open) return;
      busy = false;
      finish(false);
    };
    dialog.setAttribute("aria-labelledby", "dialog-title");
    dialog.appendChild(form);
    dialog.showModal();
  });
}

function manage(unlocked: Unlocked, action: ManageAction): (words: string) => Promise<void> {
  return async (words) => {
    await engine.ask({ kind: "manage", server, alias: unlocked.alias, words, action });
  };
}

async function cancelClosure(unlocked: Unlocked): Promise<void> {
  if (exportInTheWay()) return;
  const done = await ask({
    title: t.cancelClosureTitle,
    body: [t.closeIdentity(unlocked.alias, server), t.cancelClosureBody],
    confirm: t.cancelClosure,
    withWords: manage(unlocked, { kind: "cancel-closure" }),
  });
  if (done && session === unlocked) await reload(unlocked, { text: `${t.closureCancelled} ${t.reauthorize}`, tone: "good" });
}

// Pending deletion

async function changeHold(unlocked: Unlocked, version: Version, path: string): Promise<void> {
  if (exportInTheWay()) return;
  if (closing(unlocked)) {
    // Keeping one version of an account that is being removed whole would
    // promise what it cannot do.
    const first = await ask({ title: t.closureFirstTitle, body: [t.closureFirstBody], confirm: t.cancelClosure });
    if (first && session === unlocked) await cancelClosure(unlocked);
    return;
  }
  const held = version.state === "held";
  const done = await ask({
    title: held ? t.letGoTitle : t.keepTitle,
    body: [held ? t.letGoBody(shown(path)) : t.keepBody(shown(path))],
    confirm: held ? t.letGo : t.keep,
    withWords: manage(unlocked, { kind: held ? "release" : "recall", version_id: version.version_id }),
  });
  if (done && session === unlocked) await reload(unlocked, { text: held ? t.letGoDone : t.keptDone, tone: "good" });
}

function pendingView(unlocked: Unlocked): HTMLElement {
  const paths = knownPaths(unlocked.versions);
  const section = el(
    "section",
    {},
    el("h1", {}, t.pendingTitle),
    el("p", {}, t.pendingIntro(unlocked.lifecycle.deletion_protection_days)),
  );
  const waiting = unlocked.versions.filter((version) => version.state !== "kept");
  if (waiting.length === 0) {
    section.appendChild(el("p", {}, t.noPending));
    return section;
  }
  const list = el("ul", { class: "card plain-list" });
  for (const version of waiting) {
    const path = pathOf(version, paths);
    const facts = [`v${version.commit_seq}`, received(version.received_at)];
    if (version.content !== null) facts.push(bytes(version.content.size));
    if (version.kind === "deleted") facts.push(t.deletedRecord);
    if (version.reason !== null) facts.push(t.reasons[version.reason] ?? version.reason);
    list.appendChild(
      el(
        "li",
        { class: "row", "data-pending": version.version_id, "data-state": version.state },
        el("span", { class: "name", title: path }, shown(path)),
        el("span", { class: "meta" }, facts.join(" · ")),
        el("strong", {}, stateText(version)),
        version.state === "being-removed"
          ? null
          : button(version.state === "held" ? t.letGo : t.keep, () => void changeHold(unlocked, version, path), {
              "data-hold": version.version_id,
            }),
      ),
    );
  }
  section.appendChild(list);
  return section;
}

// Exports

function choice<V extends string>(group: string, value: V, checked: boolean, text: string, hint: string | null, onPick: (value: V) => void, disabled = false): HTMLElement {
  const radio = el("input", { type: "radio", name: group, value, disabled });
  radio.checked = checked;
  radio.addEventListener("change", () => onPick(value));
  return el("label", { class: "pick" }, radio, el("span", {}, text, hint === null ? null : el("small", {}, hint)));
}

function selectionOf(unlocked: Unlocked): Selection {
  switch (unlocked.exports.what) {
    case "selected":
      return { kind: "versions", versions: [...unlocked.selected] };
    case "current":
      return { kind: "current" };
    case "history":
      return { kind: "history" };
  }
}

async function prepare(unlocked: Unlocked): Promise<void> {
  const exports = unlocked.exports;
  const selection = selectionOf(unlocked);
  const streamed = exports.how === "stream";
  // One archive of any size: nothing is cut.
  const archiveBytes = streamed ? Number.MAX_SAFE_INTEGER : ARCHIVE_BYTES;
  say(t.preparing);
  try {
    const plan = await engine.ask({ kind: "plan", selection, archiveBytes });
    // Read again meanwhile: this plan is of the list before.
    if (session !== unlocked || unlocked.exports !== exports) return;
    unlocked.exports = {
      ...exports,
      plan,
      selection,
      archiveBytes,
      streamed,
      archives: plan.archives.map(() => ({ status: "todo", report: null, reason: null })),
    };
    unlocked.notice = null;
    render();
  } catch (failure) {
    if (session === unlocked) note(t.failed(why(failure)), "bad");
  }
}

function archiveName(unlocked: Unlocked, number: number, of: number): string {
  const account = unlocked.alias === "" ? "" : `-${unlocked.alias}`;
  return of === 1 ? `bakkit-export${account}.zip` : `bakkit-export${account}-${number}-of-${of}.zip`;
}

async function runArchive(unlocked: Unlocked, number: number): Promise<void> {
  const exports = unlocked.exports;
  const row = exports.archives[number - 1];
  if (exports.plan === null || exports.selection === null || row === undefined || exports.running !== null) return;
  const name = archiveName(unlocked, number, exports.plan.archives.length);
  let sink: FileSystemFileHandle | null = null;
  if (exports.streamed) {
    try {
      sink = await window.showSaveFilePicker!({
        suggestedName: fileName(name),
        types: [{ description: "ZIP", accept: { "application/zip": [".zip"] } }],
      });
    } catch {
      // The picker was closed without a choice.
      return;
    }
  }
  row.status = "running";
  row.report = null;
  row.reason = null;
  exports.running = number;
  exports.cancelling = false;
  exports.progress = null;
  render();
  // The button that was pressed is gone while the archive is made: the
  // focus goes to Cancel, and comes back when Cancel is gone in turn.
  document.getElementById("cancel-export")?.focus();
  try {
    const done = await engine.ask({ kind: "export", selection: exports.selection, archiveBytes: exports.archiveBytes, archive: number, sink });
    row.report = done.status.report;
    if (exports.cancelling) {
      // What a cancelled export gathered is thrown away, not saved.
      row.status = "cancelled";
    } else {
      if (done.archive !== null) save(name, done.archive);
      row.status = done.status.report.complete ? "saved" : "problems";
    }
  } catch (failure) {
    row.status = "failed";
    row.reason = why(failure);
  }
  exports.running = null;
  exports.progress = null;
  if (session === unlocked) {
    say(archiveStatus(unlocked, number));
    const onCancel = document.activeElement?.id === "cancel-export";
    render();
    if (onCancel) document.querySelector<HTMLElement>(`[data-save="${number}"]`)?.focus();
  }
}

function start(unlocked: Unlocked, number: number): void {
  if (exporting !== null) return;
  exporting = runArchive(unlocked, number).finally(() => (exporting = null));
}

function archiveStatus(unlocked: Unlocked, number: number): string {
  const row = unlocked.exports.archives[number - 1];
  if (row === undefined) return "";
  switch (row.status) {
    case "todo":
      return t.statusTodo;
    case "running":
      return unlocked.exports.cancelling ? t.cancelling : "";
    case "saved":
      return row.report === null ? "" : `${t.statusSaved(row.report.files, bytes(row.report.bytes))} ${t.statusDurable}`;
    case "problems":
      return t.statusProblems;
    case "cancelled":
      return unlocked.exports.streamed ? t.statusCancelledStream : t.statusCancelledBlob;
    case "failed":
      return t.statusFailed(row.reason ?? "");
  }
}

function showProgress(): void {
  const status = session?.exports.progress;
  const bar = document.getElementById("export-progress");
  const text = document.getElementById("export-progress-text");
  if (status === null || status === undefined || !(bar instanceof HTMLProgressElement) || text === null) return;
  bar.max = Math.max(1, status.of);
  bar.value = status.items;
  text.textContent = t.runningStatus(status.items, status.of, bytes(status.written));
}

engine.onProgress = (status) => {
  if (session === null || session.exports.running === null) return;
  session.exports.progress = status;
  showProgress();
};

function problems(report: ExportReport): HTMLElement | null {
  if (report.complete && !report.unprotected) return null;
  const box = el("div", { class: "problems" });
  if (report.stopped !== null) box.appendChild(el("p", {}, t.stoppedBecause(report.stopped)));
  if (report.failures.length > 0) {
    box.appendChild(el("p", {}, t.failuresHead));
    box.appendChild(el("ul", {}, ...report.failures.map((failure) => el("li", { "data-failure": failure.path }, `${shown(failure.path)}: ${failure.reason}`))));
  }
  if (report.mismatched.length > 0) {
    box.appendChild(el("p", {}, t.mismatchHead));
    box.appendChild(el("ul", {}, ...report.mismatched.map((path) => el("li", {}, shown(path)))));
  }
  if (report.left_out > 0) box.appendChild(el("p", {}, t.leftOut(report.left_out)));
  if (report.unprotected) box.appendChild(el("p", {}, t.unprotected));
  return box;
}

function exportsView(unlocked: Unlocked): HTMLElement {
  const exports = unlocked.exports;
  const busy = exports.running !== null;
  const choose = <K extends "what" | "how">(key: K) => (value: ExportView[K]) => {
    unlocked.exports = { ...freshExports(), what: exports.what, how: exports.how, [key]: value };
    render();
  };
  const canStream = window.showSaveFilePicker !== undefined;
  const section = el(
    "section",
    {},
    el("h1", {}, t.exportsTitle),
    el("p", {}, t.exportDoesNotClose),
    el(
      "fieldset",
      { class: "card", disabled: busy },
      el("legend", {}, t.what),
      choice("what", "selected", exports.what === "selected", t.whatSelected(unlocked.selected.size), null, choose("what"), unlocked.selected.size === 0),
      choice("what", "current", exports.what === "current", t.whatCurrent, null, choose("what")),
      choice("what", "history", exports.what === "history", t.whatHistory, null, choose("what")),
      el("p", { class: "hint" }, t.goneNote),
    ),
    el(
      "fieldset",
      { class: "card", disabled: busy },
      el("legend", {}, t.how),
      canStream ? choice("how", "stream", exports.how === "stream", t.howStream, t.howStreamHint, choose("how")) : el("p", { id: "no-stream" }, t.noStream),
      choice("how", "archives", exports.how === "archives", t.howArchives(bytes(ARCHIVE_BYTES)), t.howArchivesHint, choose("how")),
      el("p", { class: "hint" }, t.tested),
    ),
  );
  const plan = exports.plan;
  if (plan === null) {
    section.appendChild(button(t.prepare, () => void prepare(unlocked), { class: "primary", id: "prepare" }));
    return section;
  }
  const card = el("div", { class: "card", id: "export-plan" }, el("p", { id: "plan-summary" }, t.planSummary(plan.files, bytes(plan.bytes), plan.archives.length)));
  if (plan.left_out > 0) card.appendChild(el("p", { class: "banner bad", id: "left-out" }, t.leftOut(plan.left_out)));
  if (plan.files === 0 && plan.left_out === 0) {
    card.appendChild(el("p", {}, t.planEmpty));
    section.appendChild(card);
    return section;
  }
  const list = el("ol", { class: "plain-list", id: "archives" });
  plan.archives.forEach((archive, index) => {
    const number = index + 1;
    const row = exports.archives[index];
    if (row === undefined) return;
    const item = el(
      "li",
      { class: "archive", "data-archive": String(number), "data-status": row.status },
      el("strong", {}, t.archiveRow(number, plan.archives.length, archive.files, bytes(archive.bytes))),
      archive.first !== null && archive.last !== null && plan.archives.length > 1
        ? el("span", { class: "meta" }, t.fromTo(shown(archive.first), shown(archive.last)))
        : null,
    );
    if (row.status === "running") {
      add(
        item,
        el("progress", { id: "export-progress", max: "1", value: "0" }),
        el("span", { id: "export-progress-text", role: "status" }, exports.cancelling ? t.cancelling : ""),
        button(
          t.cancelExport,
          () => {
            exports.cancelling = true;
            void engine.ask({ kind: "cancel" }).catch(() => undefined);
            render();
          },
          { id: "cancel-export", disabled: exports.cancelling },
        ),
      );
    } else {
      const label = exports.streamed ? t.chooseAndStart : row.status === "todo" ? t.save : t.saveAgain;
      add(
        item,
        button(label, () => start(unlocked, number), { "data-save": String(number), disabled: busy, class: row.status === "todo" ? "primary" : "" }),
        el("span", { class: `status ${row.status}`, "data-status-text": String(number) }, archiveStatus(unlocked, number)),
        row.report === null || row.status === "cancelled" ? null : problems(row.report),
      );
    }
    list.appendChild(item);
  });
  card.appendChild(list);
  add(
    card,
    button(
      t.saveIndex,
      () => {
        if (exports.selection === null) return;
        engine.ask({ kind: "plan-index", selection: exports.selection, archiveBytes: exports.archiveBytes }).then(
          (index) => save(`bakkit-export${unlocked.alias === "" ? "" : `-${unlocked.alias}`}-list.json`, index),
          (failure: unknown) => note(t.failed(why(failure)), "bad"),
        );
      },
      { id: "save-index" },
    ),
    plan.archives.length > 1 ? el("p", { class: "hint" }, t.continueNote) : null,
  );
  section.appendChild(card);
  queueMicrotask(showProgress);
  return section;
}

// Account

async function closeAccount(unlocked: Unlocked): Promise<void> {
  if (exportInTheWay()) return;
  const days = unlocked.lifecycle.deletion_protection_days;
  const earliest = unlocked.lifecycle.server_time + days * 86_400;
  const done = await ask({
    title: t.closeDialogTitle,
    body: [
      el("p", { id: "close-identity" }, el("strong", {}, t.closeIdentity(unlocked.alias, server))),
      el("ul", {}, ...t.closeConsequences.map((line) => el("li", {}, line))),
      el("p", { id: "close-earliest" }, el("strong", {}, t.closeEarliest(utc(earliest), days))),
    ],
    confirm: t.scheduleClosure,
    danger: true,
    acknowledge: t.closeAck,
    withWords: manage(unlocked, { kind: "schedule-closure", deletion_protection_days: days }),
  });
  if (!done || session !== unlocked) return;
  await reload(unlocked);
  const closure = unlocked.lifecycle.closure;
  if (closure !== null && session === unlocked) note(t.closureScheduled(utc(closure.removal_not_before)), "plain");
}

function accountView(unlocked: Unlocked): HTMLElement {
  const lifecycle = unlocked.lifecycle;
  const facts: [string, string][] = [
    [t.accountName, unlocked.alias],
    [t.server, server],
    [t.accountId, unlocked.account.account_id],
    [t.stateLabel, t.states[lifecycle.account_state] ?? lifecycle.account_state],
    [t.storedLabel, t.stored(bytes(lifecycle.stored_bytes), lifecycle.quota_bytes === null ? null : bytes(lifecycle.quota_bytes))],
    [t.versionsLabel, t.counts(lifecycle.versions.kept, lifecycle.versions.pending, lifecycle.versions.held)],
    [t.protectionLabel, t.days(lifecycle.deletion_protection_days)],
  ];
  const section = el(
    "section",
    {},
    el("h1", {}, t.accountTitle),
    el("dl", { class: "card facts", id: "account-facts" }, ...facts.flatMap(([name, value]) => [el("dt", {}, name), el("dd", {}, value)])),
  );
  const exportFirst = button(t.exportFirst, () => go("exports"), { id: "export-first" });
  if (closing(unlocked) && lifecycle.closure !== null) {
    section.appendChild(
      el(
        "div",
        { class: "card", id: "closure-pending" },
        el("h2", {}, t.closingTitle),
        el("p", {}, t.closingBody(received(lifecycle.closure.scheduled_at), utc(lifecycle.closure.removal_not_before))),
        el("div", { class: "bar" }, exportFirst, button(t.cancelClosure, () => void cancelClosure(unlocked), { class: "primary", id: "cancel-closure" })),
      ),
    );
  } else {
    section.appendChild(
      el(
        "div",
        { class: "card", id: "close-account-card" },
        el("h2", {}, t.closeTitle),
        el("p", {}, t.closeIntro),
        el("div", { class: "bar" }, exportFirst, button(t.closeAccount, () => void closeAccount(unlocked), { class: "danger", id: "close-account" })),
      ),
    );
  }
  const events = el("ul", { class: "plain-list" });
  for (const event of [...lifecycle.events].reverse().slice(0, 50)) {
    const what = t.events[event.kind] ?? event.kind;
    events.appendChild(el("li", {}, `${utc(event.at)} · ${what}${event.version_count > 1 ? ` (${event.version_count})` : ""}`));
  }
  section.appendChild(
    el("div", { class: "card", id: "events" }, el("h2", {}, t.eventsTitle), lifecycle.events.length === 0 ? el("p", {}, t.noEvents) : events),
  );
  return section;
}

// The engine's state line. `data-engine` is what the automated check reads;
// `?measure=kdf` times the key derivation on this device.

// The source of this page and of the server that delivers it, as the AGPL
// asks (gate G11). A new tab: this one holds the unlocked account.
const SOURCE_URL = "https://github.com/hawwwran/bakkit";
add(need("license"), t.license, " ", el("a", { href: SOURCE_URL, target: "_blank", rel: "noopener noreferrer" }, t.sourceCode));

engine.ask({ kind: "versions" }).then(
  (versions) => {
    root.dataset["engine"] = "ready";
    engineStatus.textContent = t.engineLoaded(versions.repositoryFormat, versions.api);
    if (query.get("measure") !== "kdf") return;
    void engine.ask({ kind: "measure-kdf" }).then((measured) => {
      const milliseconds = Math.round(measured.millisecondsPerDerivation);
      root.dataset["kdfMs"] = String(milliseconds);
      root.dataset["wasmMemoryBytes"] = String(measured.wasmMemoryBytes);
      engineStatus.textContent = t.kdfTook(milliseconds);
    });
  },
  (failure: unknown) => {
    root.dataset["engine"] = "failed";
    engineStatus.textContent = t.engineFailed(why(failure));
  },
);

render();
