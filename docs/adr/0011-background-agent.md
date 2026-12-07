# ADR 0011: The background agent

Status: accepted (2026-12-04) for what M5 builds; section 11 says what
waits for the desktop application of M6 and what M5 leaves open. Normative
for `crates/agent/src/agent`, the key vault (`crates/core/src/vault.rs`) and
the secret source of `bakkit-platform-linux`. Builds on
[ADR 0009](0009-uploads-commits-storage-quota.md) (uploads and commits) and
[ADR 0010](0010-history-and-protected-deletion.md) (what leaves a
repository and what a client does about it).

## 1. What the agent is

A library, `bakkit_agent::agent`, that a host process runs. `Agent` is told
the time and does one bounded round of work: it looks at the selected
folders, backs up what changed and keeps a record of what it did. `run`
makes it the one agent of a session: it holds the lock, sleeps until a
folder changes, a request arrives or a pause ends, and calls the agent.

The agent has no user interface. Its hosts are `bakkit-desktop
--background` (M5, no window) and the desktop application of M6, which runs
the same agent in the process of its window. Closing that window leaves the
process and its agent running; Quit stops both.

The agent runs in the session of the logged-in user. Backup before login is
not part of version 1.

## 2. One instance

The state directory holds a lock file, locked with `flock` for as long as
the agent runs. A second start that finds it locked does not become an
agent: it asks the running one to show itself (`activate`) and ends with
success. The lock is the kernel's, so an agent that was killed leaves
nothing to clean up; the socket's name it leaves behind is removed by the
next start.

The running agent listens on a Unix socket, `agent.sock` in
`$XDG_RUNTIME_DIR/bakkit` (directory mode 0700, so only the user's own
processes connect). One request per connection, one line of JSON, one line
back:

| Request | What it does |
|---|---|
| `status` | the state, the roots, what is waiting, the issues |
| `add-root`, `remove-root`, `confirm-empty-root` | section 6 and 7 |
| `pause`, `resume` | stop and continue all work; kept across restarts |
| `rescan` | look at every root now |
| `check-account` | ask the server now what waits to be removed and whether the account is closing; no root is looked at (M6: the window sends it after an owner's operation) |
| `dismiss` | take the issues of one kind out of the list |
| `activate` | ask the host to show its window |
| `quit` | end the agent after the round it is in |

The socket carries no secret and no file content. A request that is not
one of these gets an error line and changes nothing.

The agent works on a thread of its own (`Service`); the socket, and in M6
the window, are other threads of the same process. `status` is answered
from what the agent wrote down after its last round, together with the
file it is reading at this moment and how far it is, so it never waits for
an upload. Every other request interrupts the round it arrives in: the
reading of the current file ends at the next read, nothing of that file is
committed or reported, and the file stays in the queue. That is what makes
Pause and Quit take effect while a file of many gigabytes is being sent.
A request that waits for the agent does not hold up the socket's other
clients: `status` and `activate` are answered meanwhile.

When no agent runs, a client carries the request out itself, on the state
directory and under the same lock: selecting folders, pausing and reading
what the last agent left need no agent. The answer says that none is
running. `bakkit agent status` then shows a state only when it is one that
is written down (not set up, paused, closure pending, access revoked):
whether the keyring opens and the server answers, only a running agent
knows. `quit` and `activate` are refused
then. The command line for all of it is `bakkit agent <request>`.

## 3. Local state

`$XDG_STATE_HOME/bakkit` (mode 0700):

| File | Content |
|---|---|
| `agent.db` | SQLite: the account, the roots, what was backed up, the queue, the spool's index, issues |
| `vault` | the device's keys, encrypted (section 4) |
| `spool/` | sealed objects captured while offline (section 9) |
| `lock` | the instance lock |

The database is a cache and a queue, not a second source of truth. What a
repository contains is what the server lists. The table `files` records,
for every path of a root, the version this device last committed: file ID,
kind, size, mode, modification time, content hash and commit number. It is
what makes an unchanged file cost one `lstat` and no read. A record is
marked stale, and its file backed up again, when the server's events say
that a version this device relies on is leaving (section 10).

A device that is set up for an account that already has backups starts
with an empty table and new roots: it backs its folders up as new files,
whose chunks are stored already where the content is the same. It does not
adopt the roots of another device.

SQLite runs in WAL mode with `synchronous = FULL`: what the queue accepted
survives a crash and a power cut.

## 4. Keys without the recovery words

A device that backs up unattended needs the device signing key and the two
data keys of the repository (content and deduplication). It does not need
and does not keep the read key, the management key or the recovery words:
whoever steals the device's storage cannot close the account or ask for the
removal of a version.

The three secrets are kept in `vault`, 140 bytes:

```
"BKV1" ‖ fixed[16] salt ‖ fixed[12] nonce ‖ AES-256-GCM ciphertext and tag
key   = HKDF-SHA-256(salt = salt, ikm = secret of the Secret portal,
                     info = "bakkit/v1/vault-key")
aad   = "BKV1" ‖ salt ‖ account_id ‖ repository_id
plain = fixed[32] device_seed ‖ fixed[32] content_master ‖ fixed[32] dedup_key
```

Every vault has a salt of its own, so a vault written again (a device
enrolled anew) never uses a key twice. A vault copied beside another
repository's state does not open there.

The secret comes from the desktop's Secret portal
(`org.freedesktop.portal.Secret`), which hands each application its own
secret out of the user's keyring. With the keyring unlocked, the agent
starts without anyone typing anything.

When the portal is missing, the keyring is locked, the prompt is dismissed
or the secret does not open the vault, the agent is `LOCKED`: it backs
nothing up and says why. A session without a portal is asked again every
30 seconds, which nobody sees. A keyring that was there and gave nothing
is asked again after fifteen minutes, or at once on `rescan`: asking a
locked keyring puts a prompt on the screen, and one that was dismissed
should not come back by itself. There is no
fallback. Nothing in the state directory holds a key in a form that opens
without the keyring, and setup asks the keyring before it does anything
else: without one it shows no recovery words, claims nothing and writes
nothing (acceptance C10).

`bakkit_agent` sees the portal as a `SecretSource`: a function that returns
the secret, `Locked` or `Unavailable`. The real one is in
`bakkit-platform-linux`; tests use a fixed secret.

The command line of M3 keeps its device key in a file of mode 0600 in a
directory the caller names. That is a tool for tests and emergencies and is
not what the agent does.

## 5. Setting a device up

`bakkit-desktop --setup <server>`, until M6 has a window for it. With the
server's address and the alias:

- an unclaimed account is claimed (ADR 0008, section 3) with a new device
  key. The 24 recovery words are made on the device and shown once, before
  the claim is sent;
- a claimed account gets this device enrolled: the recovery words, read
  from standard input, open the envelope, and the management key signs
  operation 1 for a new device key.

Either way the words are used once and dropped. The vault is written
before the claim or the enrollment is sent, so a key the server accepted is
never one this device has lost. Setup takes the instance lock: it does not
run beside an agent.

The state directory belongs to one account. Setting it up for another one
is refused; enrolling again for the same account (after a cancelled
closure, or after the device was revoked) writes a new vault and clears
what stopped the agent. When the server does not take the new key, the
vault that was there is put back: the key in it may be one that still
works.

## 6. Roots

A root is a directory the user selected, with a random 16-byte ID given
when it is added. The ID, not the name, is what versions carry, so
`/a/docs` and `/b/docs` are two roots and restore into two directories.

A root is refused when its path, resolved to its real location, is inside
another root, contains one, or is the same one. Nested roots would back
every file up twice and make "which root was this deleted from" a guess.
The agent's own state and runtime directories, and anything inside them,
are refused as well. A root that contains them, a whole home directory for
one, is accepted, and they are left out of it.

Removing a root from the agent stops watching it and forgets what was
recorded for it. It commits nothing and schedules nothing: the versions
stay as they are on the server (MUST-41).

Not backed up, wherever they are: the agent's own state and runtime
directories, sockets, pipes and devices. Exclusions the user chooses come
with the settings of M6.

## 7. What counts as changed, deleted or unavailable

The rules of `backup_tree` (ADR 0010, section 13), with the local `files`
table in place of the catalog:

- Same kind, size, mode and modification time as recorded: unchanged, not
  read.
- Only the time differs: the content is hashed. Equal content makes no
  version, and the new time is recorded so that the file is not read again.
- A symbolic link is backed up as a link. Its target is never opened, so a
  link that points outside the root brings nothing from there. That holds
  for a link that takes the place of a folder as well: a path below it is
  no longer a path of the root, and its file is gone from there. A link
  where the selected folder itself was makes the root unavailable.
- A file is read between two looks at its kind, size, mode and time. If
  they differ, no version is made and the file is read again after 5 and
  after 30 seconds. When it changed during the third read as well, the
  agent reports the file as changing (`file-changing`: "the version on the
  server is an older one") and tries again in ten minutes. This says nothing about the consistency of a database file that
  an application has open: a file can be consistent at every `stat` and
  still be caught between two writes.
- A file that cannot be read is reported (`file-unreadable`) and tried
  again in ten minutes. It does not stop the others.

A **deletion** is recorded only when all of these hold: the root is
available, the path is still missing 30 seconds after it was first seen
missing, and, when a rescan found it missing, the rescan could list every
directory of the root. A program that saves by writing a temporary file
and renaming it over the old one is seen as a change, and so is one that
deletes a file and writes it again.

A root is **unavailable** when its directory is missing, is not a
directory, cannot be read, or lists as empty while files are recorded for
it (a drive that is not mounted shows exactly that). An unavailable root
records no deletion at all. The agent reports it (`root-unavailable`) and
looks again every minute. When the files really are gone, the user says so
(`confirm-empty-root`), and only then are the deletions recorded. The
confirmation is for the root as it is at that moment; it is forgotten when
the root has files again.

## 8. Watching, rescanning, the queue

The kernel reports changes below a root through inotify, one watch per
directory. A change to a file becomes a row of the table `dirty`, and the
path is looked at once it has been quiet for two seconds, or 60 seconds
after its first change if it never gets quiet. A change to a directory (a
new one, a removed one, a move) sets the root's rescan flag instead.

A rescan lists the whole root and compares it with `files`. It happens when
the agent starts, when the flag is set, when the kernel reports that it
dropped events (every root is rescanned then), on request and every hour.
A rescan that found directories it had no watch on runs once more, for
what was created in them before the watch existed. inotify is an
optimisation: what makes the backup complete is the rescan. When the
kernel's limit of watches is reached, the agent says so (`watch-limit`)
and the hourly rescan finds the changes it is not told about.

The queue is the table `dirty` and the rescan flags, both in the database.
An agent that is killed loses the events it had not read yet; the rescan at
its next start finds what they were about.

Every pause of the agent is a time of the wall clock. A machine that slept
needs nothing of its own: the first round after it finds due whatever came
due meanwhile, the reconnection and the rescan among them, and it looks at
a path as it is then, not as it was when the pause began.

## 9. Offline: the spool

While the server cannot be reached, a changed file is captured into the
spool: the same sealed objects an upload would send, each in a file of its
own with a hash of its bytes at the end, and a row that says which version
they make. They are ciphertext under the repository's keys; the spool
holds no plaintext and no file name. A deletion is a row without objects.

The spool has a budget (1 GiB by default). A capture that does not fit is
not made: the path stays in the queue, and the agent remembers that a
state of it went by. When the server is back, the spool is sent in the
order it was captured and committed, then the queue is worked off with
the files as they are by then. For a file that changed five times while
only two captures fitted, the server gets those two and the current
content. The states in between were never stored anywhere, and the agent
says so (`missed-versions`: "N changes to M files were not captured while
this device was offline"). A state counts once, however often the agent
looked at it.

A file is protected when the server acknowledged its commit, not when it
reached the spool: the status counts spooled versions apart, and the state
is not `IDLE_PROTECTED` while there are any.

A spool file that no longer has the bytes it was written with (a failing
disk, an interrupted write) is not sent. Its version is dropped, the file
is queued again and backed up as it is now, and the agent says so
(`spool-damaged`).

## 10. State and issues

The agent is in one state, the first of this list that applies:

| State | When |
|---|---|
| `INITIAL_SETUP` | no account is set up |
| `LOCKED` | the vault does not open (section 4) |
| `ACCESS_REVOKED` | the server refuses the device's key, or the account was reset or closed |
| `CLOSURE_PENDING` | the account's closure is pending |
| `CORRUPTION_DETECTED` | reserved for the scrub of plan section 13; nothing raises it yet |
| `QUOTA_BLOCKED` | the server refused an upload for lack of room |
| `ERROR` | the server answered something the agent cannot act on; it asks again after a minute |
| `PAUSED` | the user paused it |
| `OFFLINE` | the server cannot be reached |
| `SCANNING` | a root waits for its rescan |
| `UPLOADING` | paths wait in the queue, or versions in the spool |
| `IDLE_PROTECTED` | none of the above |

So a finished upload does not hide a revoked key. Beside the state there is
a list of issues, each with a kind, what it is about, when it was first and
last seen and how often. An issue that repeats is one issue with a count.
An issue about a condition (a root that is unavailable, a full quota)
leaves the list when the condition ends; one about something that happened
(missed versions, a damaged spool file) stays until it is dismissed.
Versions on their way out are an issue (`versions-leaving`) and not a
state: the backup goes on.

Offline, the agent asks the server again after 15 seconds and then at
doubling intervals up to five minutes, until a round of work went well. A
file the server refuses for a reason of its own is reported
(`file-failed`) and waits ten minutes, so that the others are not held up
behind it. With a full quota it tries again
every ten minutes; nothing is dropped or removed to make room, and no
version of any file is made meanwhile, small or large.

When it connects and every fifteen minutes after, the agent reads the
account's lifecycle status and the events after the last one it has seen
(ADR 0010, section 12). New events make it read the list of versions: a
record whose version is no longer retained or held is marked stale, so the
file is backed up again while it exists (ADR 0010, section 13).

The status also says how far the server's record goes (ADR 0010, section
10). When its last commit number or its newest event is below the last this
device committed or read, or a commit is given a number this device had
before, the server went back: to a copy of itself, or by losing its latest
writes. The agent says so (`server-went-back`, until it is dismissed),
backs up again every file whose recorded version has a number after the
server's last, since the server gives those numbers out again, and reads
later events from where the server's record or its own ends, whichever is
earlier; after a commit, from the first. A deletion the server lost is not
sent again: the agent keeps no record of a file it deleted. A server older
than the fields is not checked.

When the account's closure is pending the agent stops writing: the server
would refuse, and the device's key is revoked (ADR 0010, section 6). It
keeps asking, without a device session, what state the account is in.
After a cancelled closure the device has to be enrolled again, which needs
the recovery words; until then the state is `ACCESS_REVOKED`.

## 11. What M5 does not have

Waiting for M6:

- A window, a tray icon and desktop notifications. Until then the state
  and the issues are read with `bakkit agent status`.
- Folder access through the portal's file chooser inside a Flatpak
  (gate G4). The agent takes plain paths.
- Exclusions chosen by the user, a bandwidth cap and autostart.

Limits of the agent as it is:

- A file replaced by another one of the same size, mode and modification
  time (to the nanosecond) is not noticed, as by every tool that does not
  read everything every time.
- A file system mounted below a root that goes away leaves an empty
  directory in a root that is otherwise there. Its files are recorded as
  deleted after the grace period. Only a root that is a mount point itself
  is protected by section 7. The versions stay in the history either way.
- When the answer to a commit is lost, or the agent is killed before it
  recorded it, the same files are backed up once more: one version too
  many, none too few. It is a version of the same file: the ID of a new
  file is stored in the queue before its first upload, so that a later
  deletion ends the file and not one of two.
- A full quota stops every upload, also of files that would fit.
- A request interrupts the reading of files, not the listing of a folder
  or a request to the server that is under way: behind a rescan of a very
  large folder it waits, and after 100 seconds it is refused and not
  carried out later. The state in
  `status` is the one of the agent's last round: as old as the round in
  progress, which ends after the file with which it has read 256 MiB, or
  as old as the agent's sleep. A drive that came back shows as available
  when the agent has looked again, within a minute.
- A path that keeps changing for longer than a minute is read while it
  changes, then again after 5 and 30 seconds, and after that reported and
  left for ten minutes, also when it came to rest in between.
- Rename detection: a renamed file is a deletion and a new file whose
  chunks are stored already.
- The agent does not adopt the roots another device backed up.
