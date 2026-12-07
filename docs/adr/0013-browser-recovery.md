# ADR 0013: Recovery and account exit in the browser

Status: accepted (M7)

## Context

Somebody who has lost every device, or never wants to install anything,
must be able to get everything back with the server's address, the account
name and the recovery words, and to close the account or take a closure
back (plan section 11, DESIGN.md "Browser recovery and exit", W01 to W12).
The page that does this is served by the Bakkit server itself.

Two things shape the design. The browser has to run the same decryption,
catalog and lifecycle logic as the desktop, or the two drift apart. And an
account may be larger than the memory a page can have: an export may hold
neither the account nor one large file in memory.

## Decision

### 1. One client, two transports

Everything that talks to the server lives in a crate of its own,
`bakkit-client` (moved out of `bakkit-agent`): the account client,
sessions, the catalog, read leases, uploads, recovery, and the export of
section 4. The agent, the command line and the WebAssembly build use it.
This amends ADR 0001: `bakkit-wasm` depends on `bakkit-core`,
`bakkit-protocol` and `bakkit-client`, and still on nothing that touches a
file, a thread or a native socket; the verifier's dependency check
enforces it.

The client's code is blocking, as ADR 0006 decided. The transport behind
it is chosen by the target:

| Target | Transport | Redirects |
|---|---|---|
| native | `ureq` (ADR 0006) | never followed |
| `wasm32` | synchronous `XMLHttpRequest` inside a dedicated worker | the browser follows them; the answer is refused afterwards when its URL is not the one asked for |

A synchronous request is allowed in a worker and blocks only the worker.
It is what lets the same Rust code run unchanged: an asynchronous
transport would have meant a second, asynchronous copy of the client. The
page's Content-Security-Policy (`connect-src 'self'`) keeps every request
on the server's origin whatever a redirect says.

On `wasm32` a retry does not wait (a worker cannot sleep without blocking
its messages), and time for lease renewal comes from `performance.now()`.

### 2. Where the keys are

| Place | Holds |
|---|---|
| worker (WebAssembly memory) | the read key, the two data keys, the read session's token, the catalog |
| page | what it shows: names, sizes, states, the account's ID |
| URL, `localStorage`, `sessionStorage`, cookies, IndexedDB, caches | nothing |

The recovery words are typed into the page, handed to the worker and
cleared from the field. The worker derives the keys, keeps the read key
and the data keys and drops the management key.

**Lock** ends the worker, and with it everything it held, and starts an
empty one. The page forgets what it showed. After 15 minutes without input
the page locks by itself; a running export counts as activity.
`?lock-after=<seconds>` can shorten that time and cannot lengthen it.

**A change to the account takes the words again**, as the desktop does
(ADR 0012, section 3): recalling a version, ending a hold, scheduling or
cancelling a closure. `manage` fetches and opens the envelope again,
signs the one request with the management key and drops it. No session
state is needed and none is changed, so a stolen unlocked page can read
and export and cannot close the account.

None of this protects against the server the page comes from. A server
that delivers other code gets the words. The page says where it comes
from and that it should be used with a server and a device the user
trusts; it does not claim that WebAssembly changes this.

### 3. What the page shows

The worker reads every version's record once and gives the page a flat
list. The page groups it: Files (the tree of what exists now), History
(every file with a version left, deleted ones included), Pending deletion
(versions on their way out and held ones).

A root has no name on the server: which folder of which computer it was is
known to that computer only. The page and the exports call it
`folder-<first 8 hex digits of the root ID>`.

A name from a backup is data. The page is built from DOM elements and text
nodes only; no string is parsed as markup anywhere. A control character in
a name is shown as its control picture (U+2400 and on), so a name stays
one line and nothing in it is invisible; the full path is the element's
title. A file downloaded by itself is handed to the browser as
`application/octet-stream` with the `download` attribute: an HTML or SVG
file from a backup is saved, never opened in the server's origin. The
policy of the server (`script-src 'self' 'wasm-unsafe-eval'`, no inline
script, no other origin) is the second line behind this.

### 4. Export

What can be chosen:

| Selection | Holds |
|---|---|
| selected | the versions ticked under Files and History |
| current | every file that exists now, as it is now |
| history | every version that can still be read: kept, waiting for removal, held |

Names in an archive:

- a file as it is now: `<root folder>/<path>`;
- any other version, in a history export or when its plain name is taken:
  `_history/<root folder>/<directory>/<name> (v<commit> <state>)<.extension>`,
  with the state `kept`, `pending` or `held`;
- a backslash and every control character become `_`; a name counts as
  taken also by one that differs from it only in case, and when it is a
  folder that another entry needs, because Windows and macOS unpack such
  two into one; a name that is still taken gets a number. A version is
  left out for its name only when one of its folders is another file's
  name, which no number on its own name mends;
- a symbolic link is named in the index with its target and is not made;
- a version the server is already removing, and one whose record cannot be
  read, are listed as left out, with the reason, in the index of every
  archive of the export: none of them is all of what was asked for.

The archive is ZIP as other tools read it, written by a small writer in
`bakkit-core` that touches no file: ZIP64 structures always (one code
path for 5 bytes and 5 GiB), stored without compression (the data is
already what the user's files are, and the cost is the browser's CPU),
sizes and CRC-32 in data descriptors (they are known only after the last
chunk), UTF-8 names, Unix mode and modification time.

The export runs in steps of one chunk. Between two steps the worker's
event loop runs, so a cancellation is seen and a slow disk holds the
export back instead of filling memory. Every chunk is authenticated and
every file's SHA-256 and size are checked against its manifest while it is
decrypted (ADR 0007); the server's record of a version's objects, its
reference digest, is compared with the digest computed from the manifest
and chunk lists as decrypted, which is the one the backing-up device signed
(ADR 0009, section 6).

**An archive never says more than is true.** Each one ends with
`bakkit-export-index.json`: account, repository, selection, the archive's
number, and for every item its path, IDs, commit, state, size, SHA-256 and
what became of it.

| What happened | In the archive | Export goes on |
|---|---|---|
| a chunk is missing or damaged | the file as far as it was read, a note `<name>.bakkit-incomplete.txt` beside it, `incomplete` in the index | yes, with the next file |
| the server stops answering, or refuses | the same for the file at hand; the rest `not-exported` | no |
| cancelled by the user | the same | no |
| whole, but the server's record differs from the signed one | the file, `exported-record-mismatch` in the index | yes |

The note takes a name no entry of the archive has: a backup can hold the
unpacked note of an earlier export.

`complete` in the index is true only when every item is whole and
nothing was left out. The page repeats this: an archive with a failure, or
of an export that had to leave a version out, is "NOT complete" and names
each affected file; a cancelled export saves
nothing when it was gathered in memory, and leaves a valid archive that
says it is incomplete when it was being written to a file. A finished
download is called "handed to the browser", with the sentence that this
does not prove it is on disk. Nothing an export finds changes the account;
a closure is only ever its own, confirmed, request (section 6).

### 5. Saving

| Way | Where | Memory |
|---|---|---|
| straight into one file | browsers with the File System Access API (`showSaveFilePicker`: Chromium on desktop) | one chunk |
| bounded archives | everywhere | one archive |

Written straight into a file, the export is one archive of any size: the
page asks where to save, the worker writes each piece as it is made.

Everywhere else the export is cut into independent archives of at most
256 MiB of content, each whole by itself with its own index, each saved as
an ordinary download. A file larger than the limit gets an archive of its
own, which that browser has to hold whole; the page says so before
anything is transferred. The page shows the list of archives with their
sizes first, offers the list of all archives as a file, and saves one
archive per press. A minute after an archive was handed to the browser the
page lets go of it, so that a long export does not keep every archive in
the browser's store. The cut depends only on the list of versions, so the
numbering is the same on another day or in another browser as long as that
list is: nothing new was backed up and the server removed no older version.
A user ticks archives off and goes on with the next number; the page says
to start again with number 1 when the next archive does not begin with the
file the saved list gives for it.

Considered and not done: a service worker that streams a download (works
in more browsers, but a second moving part with its own lifetime, and a
page that cannot tell whether the download is still being read), and
staging the archive in the origin's private file system (doubles the disk
use and still ends in one large download).

### 6. Leases, closure and holds

An export or a single download opens a read lease before the first object
and gives it back at the end, also when cancelled (ADR 0010). It renews
the lease as it goes; when the server gives none or the lease was lost,
the export goes on and its report and index say that no lease covered all
of it. Lock during an export or a download asks the worker to stop first,
so that the lease goes back, and ends the worker after three seconds at
the latest; what an export had gathered by then is not saved.

Closing the account is its own page and its own dialog: the account and
the server by name, what stops and what is removed, the server's delay and
the time before which nothing is removed (the server's time plus the
server's delay; after the request the page shows the time the server
set), the words, and a tick. The request states the delay the user saw and
the server refuses another (ADR 0010). While a closure is pending the page
says so on every screen and offers the export and the cancellation.
Keeping a version of a closing account first offers the cancellation,
because a hold changes nothing while the account is removed as a whole.

### 7. Languages

English and Czech, chosen by the browser's language; `?lang=en` or
`?lang=cs` overrides it. Nothing is stored. What the recovery engine or
the server reports when something fails is shown as it is, in English,
after a sentence in the page's language. Recovery words are English in
both.

### 8. How it is checked

`scripts/browser-flows` drives headless Chrome over the DevTools protocol
with Node's built-ins, no package (`scripts/lib/chrome.mjs`). It clicks
and types as a user would, records every request of the page and its
worker, and fails on any console error, exception or blocked load. The
accounts are made with the command line client against the real PHP
server. What comes out of the browser is judged by tools that are not
Bakkit's: `unzip -t` and Python's `zipfile` read each archive, and each
file's SHA-256 is compared with the file that was backed up.

Headless Chrome shows no file picker. The 5 GiB check gives the page a
file handle of the origin's private file system in the picker's place: the
same kind of handle, written by the same code. Memory is the proportional
set size of Chrome and all its processes, sampled twice a second. The
requests are recorded without their bodies: left at its default, the
inspector keeps a copy of every answer for whoever inspects the page,
about 300 MiB of them during an export, which is memory of the check's
instrument and of no user's browser.

## Consequences

- The desktop, the command line and the browser read, verify and export
  with the same code. The export engine is not tied to the browser.
- One request at a time: an export fetches chunk after chunk. It is slower
  than parallel requests would be and keeps memory at one chunk.
- A browser without the File System Access API holds one archive in its
  own blob store, and a file larger than the limit whole.
- Only Chrome is driven by the checks. Firefox and Safari use the bounded
  archives; that they do is a manual check (`M7-OTHER-BROWSERS`).
- The words typed into a page are as safe as the server that delivers the
  page. This cannot be fixed in the page.
