# ADR 0009: Uploads, commits, storage and quota

Status: accepted (2026-12-03). Normative for the server's upload and read
routes, its storage layout and accounting, `bakkit-protocol` and the agent's
backup and restore paths. Builds on [ADR 0007](0007-format-v1-keys-nonces-objects.md)
(objects) and [ADR 0008](0008-accounts-keys-signed-messages-roles.md) (keys,
sessions, canonical messages).

The server stores ciphertext objects it cannot read and a reference graph of
opaque IDs. SQL and the filesystem have no common transaction, so the design
keeps the boundary between them small: one object at a time crosses it, and a
commit is SQL only.

## 1. What the server knows

| Thing | Server sees |
|---|---|
| object | type (1 chunk, 2 manifest, 3 chunk list), ID (32 bytes for a chunk, 16 otherwise), ciphertext length, SHA-256 of the ciphertext, the IDs of the objects it refers to |
| version | `version_id` (16 bytes, the manifest's ID for a content version, random for a tombstone), `file_id`, `root_id`, kind (1 content, 2 tombstone), `manifest_id`, `reference_digest`, the committing device's key ID and signature, `commit_seq`, server time of receipt |

Names, paths, sizes of files, modes and times are inside manifests,
though a file's size can be read off the lengths of its chunks
([threat model](../threat-model.md), section 4). The
catalog of a repository is its list of versions: the current tree of a root
is the latest version of each `file_id` that is not a tombstone, and the
paths come from the manifests. Format v1 has no separate catalog object.

A tombstone is a version of kind 2 with no manifest: the device states that
the source file was deleted. Nothing but a committed tombstone means that.

## 2. References and their digest

An object's references are the objects its plaintext names, in the order of
the plaintext: a manifest lists its chunks or its chunk lists, a chunk list
its chunks. A chunk refers to nothing.

```
D(object) = SHA-256("bakkit/v1/references" 0x00
                    ‖ u8 type ‖ bytes id ‖ u32 n
                    ‖ n × (u8 child_type ‖ bytes child_id ‖ fixed[32] D(child)))
```

`D` of a chunk is the same formula with `n = 0`. The digest of a manifest
therefore covers every object a file version needs, in order, through any
number of chunk lists, and each party can compute it with what it has: the
writer from the plaintext it builds, the server from declared references and
the stored digests of the children, the restorer from the manifest and chunk
lists it decrypted.

The client declares an object's references when it plans the object. The
server stores them as edges of the graph and stores `D(object)`. A reference
to an object of another repository, to an unknown object or to one that is
being purged is refused. Declared references are trusted only as far as the
declaring repository's own data goes: a wrong declaration can at worst let
that repository's own objects be collected early, and the commit refuses
one whose digest is not the signed one (section 6).

API limit: an object declares at most 4096 references. The writer puts at
most 4096 chunks into one chunk list (the format allows 65536), so a file of
up to 4096 lists, about 16 TiB at the average chunk size, fits.

## 3. Upload lifecycle

An upload is a client-chosen `upload_id` (16 random bytes) owned by one
device key of one repository. It is not tied to a session: when a session
expires, the device opens another and continues.

1. **Plan** (`POST .../uploads/{upload_id}/plan`): a batch of objects, each
   with type, ID, ciphertext length, SHA-256 and references. For each object
   the answer is `stored` (the repository already has it; nothing to send) or
   `upload`. For the objects to upload the server reserves their charge
   (section 5) in the same transaction that checks the limits, under the
   locks of section 5. If it does not fit, nothing of the batch is reserved and the answer is `QUOTA_EXCEEDED`
   with `required_bytes` and `available_bytes`. The first plan creates the
   upload. Planning the same object again with the same values returns its
   current state; with other values it is `PLAN_MISMATCH`, and so is a plan
   that declares other references for an object than the repository has
   stored for it.
2. **Object** (`POST .../uploads/{upload_id}/objects/{type}/{object_id}`):
   the ciphertext as the body. Refused before any byte is read unless the
   object is planned in this upload and `Content-Length` equals the planned
   length. The server streams at most the planned length into a file in
   private staging, hashes while it writes, and compares length and SHA-256
   with the plan. Then it publishes (section 4).
3. **Commit** (`POST .../uploads/{upload_id}/commit`): the versions this
   upload creates, signed by the device (section 6). One SQL transaction
   checks that every manifest is stored in this repository with the digest
   the commit names, inserts the versions with consecutive `commit_seq` and
   closes the upload. Nothing on the filesystem changes, so a commit is
   either there or not. A commit of tombstones alone brings no object and
   needs no plan: the commit creates its upload, and a refused commit
   leaves none behind.
4. **Abort** (`POST .../uploads/{upload_id}/abort`), or expiry 24 hours after
   the last plan or object: reservations are released, staging files removed.

Committing an upload again with the same signed bytes returns the first
answer; with other bytes it is `UPLOAD_CLOSED`. Objects stored by an upload
stay stored when it is aborted; if no version comes to refer to them they
are orphans (section 7).

Limits: 256 objects and 8192 references per plan request, 1 MiB per plan or
commit body, 100000 objects per upload, 256 versions per commit, and
4 MiB + 1 KiB per object, which holds the largest chunk and keeps a request
below the body limits shared hosts commonly have.

## 4. Storage and publication

```
<storage_dir>/objects/<repository_id hex>/<type>/<first two hex digits of id>/<id hex>
<storage_dir>/staging/<upload_id hex>/<type>-<id hex>.<16 random hex digits>
```

Every attempt to send an object writes a staging file of its own, created
exclusively. Two requests for the same object therefore never share a file,
and a retry cannot truncate bytes that an earlier attempt already renamed
into place.

Paths are built only from IDs that were parsed as hex of the right length.
`storage_dir` is outside the published directory.

Publishing one object:

1. the staging file is complete, verified and flushed to disk (`fsync`);
2. inside the transaction of step 3, which holds the account's lock:
   when the final name does not exist, `rename(staging, final)`. Every
   writer of a repository's final names holds that lock, so nothing
   creates the name between the look and the rename, and an existing
   object is never replaced;
3. that SQL transaction inserts the object row with its edges and digest,
   moves its charge from reserved to stored and marks it stored in the
   upload;
4. a staging file that is still there, because the object existed, is
   removed.

Step 2 was a `link()` at first, which fails by itself when the name exists.
Shared hosts disable `link()` (the first real host did, with `symlink()`),
so the lock that step 3 takes anyway does the excluding.

When step 2 or 3 finds the object already there (another upload was first,
or an earlier attempt of this one got that far), the existing object stays:
the server never compares or replaces ciphertext under an existing ID. The
upload's reservation for it is released and the object counts as stored.
Two valid ciphertexts of one ID can differ (compression), and both open to
the same plaintext, so "first one wins" loses nothing.

Objects are immutable from step 2 on. No route writes to an existing final
path, and nothing in M3 deletes a referenced object.

PHP cannot `fsync` a directory, so the durability of the new directory entry
is the filesystem's. A crash can therefore lose a file whose row exists; the
reconciler (section 7) finds that and reports it, and the client's retry of
an unacknowledged upload stores the object again.

## 5. Quota and accounting

Every object is charged its ciphertext length plus 256 bytes for its rows.
An account has

- `stored_bytes`: charges of its stored objects, each object once however
  many versions or uploads refer to it;
- `reserved_bytes`: charges of planned objects not stored yet. Staging files
  are covered by these reservations.

The same two sums exist for the whole server. Limits, all from the
configuration:

| Limit | Rule |
|---|---|
| account `quota_bytes` | `stored + reserved + new ≤ quota_bytes`; without one, the global limit |
| `storage.global_limit_bytes` | the same with the server's sums; without one, no limit |
| `operational_reserve_bytes` | free space of the storage filesystem minus the new bytes must stay above it; otherwise intake stops with `STORAGE_UNAVAILABLE` |

The installer sets no limit: it cannot know what a hosting plan allows, and
a made-up number reads as space the owner has. A client gets `quota_bytes`
`null` then and shows what is used and nothing as free.

Two uploads that plan the same missing object both reserve it; the one that
does not publish releases its reservation. This overestimates for a short
time and never underestimates. Capacity is released only after the bytes it
stood for are gone: staging files before a reservation, an orphan's file
before its stored charge.

Reading, recovery, device management and closure do not go through these
checks. A full quota refuses new reservations and nothing else.

The sums are rows of the table `storage_usage`: one per account and one for
the server, which the migration creates. Every transaction that changes
storage (plan, publication, commit, abort, expiry, purge, removal of an
unknown file) holds the database's one write lock from its first statement
(ADR 0015), so these transactions wait for each other across accounts,
which is what keeps the global limit exact; they are short and touch no
file content. "The account's lock" in this ADR and in ADR 0010 means such
a transaction. Until ADR 0015 these were row locks taken in one order: the
account's row, the account's usage row, the server's usage row.

## 6. The signed commit

```
"bakkit/v1/commit" 0x00
fixed[16] server_id ‖ fixed[16] account_id ‖ fixed[16] repository_id ‖ u64 epoch
‖ fixed[16] key_id ‖ fixed[16] upload_id ‖ u32 n
‖ n × (fixed[16] version_id ‖ fixed[16] file_id ‖ fixed[16] root_id ‖ u8 kind
       ‖ fixed[16] manifest_id ‖ fixed[32] reference_digest)
```

For a tombstone `manifest_id` and `reference_digest` are zero. The device
signs these bytes with its key; the request also carries a backup session.
The server verifies the signature, compares each `reference_digest` with the
digest it stored for the manifest, and keeps the signature with the
versions.

A restorer recomputes `D(manifest)` from what it decrypted and compares it
with the version's `reference_digest`. A difference means the server's
record is not what the device signed, and the restorer reports it even
though the data itself verified. The restorer does not read the server's
graph: a graph changed behind an unchanged digest shows only once an object
it let go is missing.

A version is unique by `version_id`. `commit_seq` is one counter per
repository, assigned in the commit transaction; it orders versions for every
later decision, and client clocks order nothing. The counter is kept with
the repository and a number is given once: the number of a version that was
removed (ADR 0010, section 4) does not come back.

## 7. Reconciler

Cron runs bounded steps; each is safe to repeat and to interrupt.

| Found | Action |
|---|---|
| upload past its expiry, or aborted with files left | remove its staging files, then release its reservations and close it |
| staging directory without an open upload | remove it |
| stored object with no version or stored object referring to it, not planned by any open upload, older than 24 hours | mark it purging, remove the file, then remove the row and its stored charge |
| object row whose file is missing | mark the object missing and count it for the administrator's report; never silently drop the row |
| file under `objects/` without a row, older than 24 hours | remove it: a publication that stopped between rename and SQL, never acknowledged |

A plan that names an object in state purging is refused with `OBJECT_BUSY`
and `Retry-After`, and so is its ciphertext if the purge began after the
plan; a client that needs the object plans it again once the purge is done,
which takes the server a moment. A reference to a purging object that the
upload does not plan itself is `REFERENCE_UNKNOWN`. A purge removes the file
and the row under the locks of section 5 after a second look at the row, so
two cron runs that overlap cannot remove the file of an object that was
stored again in between.

A missing object is answered `upload` in a plan, and the next upload of it
replaces it: the row takes the new length and hash, the charge is adjusted
and the state is stored again. Any valid ciphertext of an ID opens to the
same plaintext, so a client that still has the file repairs the repository
by backing it up. A file that is in the way of that upload and is not the
object the row describes, a truncated one for example, is removed for it.
A missing object that nothing refers to is purged like any other orphan. When the scan finds the file of a missing object back with
the recorded length, as after an outage of the storage, it puts the state
back to stored. The state is the reconciler's record for the administrator
and for plans; whether an object can be read is decided by its file
(section 8).

Orphans are collected in up to three passes per run, so that a manifest, its
chunk lists and their chunks go in one run and not on three days. An unknown
file is removed under the locks of section 5 after a second look for its
row: a publication that has renamed the file and not yet committed its row
holds those locks. Files below a directory that is no repository of this
server are left alone.

Purging of data that a version ever referred to belongs to deletion
protection ([ADR 0010](0010-history-and-protected-deletion.md), section 4)
and is not done by this reconciler.

## 8. Reading

| Route | Answer |
|---|---|
| `GET .../versions?after={commit_seq}&limit=` | versions in `commit_seq` order, at most 1000 per page |
| `GET .../objects/{type}/{object_id}` | the ciphertext, `application/octet-stream`, with its length |
| `GET .../usage` | quota, stored and reserved bytes |

All three need a session of scope read (a backup session includes it). An
object is served only from the session's repository. An object the server
has on record and whose file is not there with the recorded length at the
time of the request is `410 OBJECT_LOST`, which a client can tell from an ID
the repository never had (`404 OBJECT_NOT_FOUND`).

## 9. Routes

| Route | Authentication |
|---|---|
| `POST /api/v1/accounts/{account_id}/uploads/{upload_id}/plan` | backup session of the upload's device |
| `POST /api/v1/accounts/{account_id}/uploads/{upload_id}/objects/{type}/{object_id}` | the same |
| `POST /api/v1/accounts/{account_id}/uploads/{upload_id}/commit` | the same, and the device's signature of section 6 |
| `POST /api/v1/accounts/{account_id}/uploads/{upload_id}/abort` | the same |
| `GET /api/v1/accounts/{account_id}/versions` | read session |
| `GET /api/v1/accounts/{account_id}/objects/{type}/{object_id}` | read session |
| `GET /api/v1/accounts/{account_id}/usage` | read session |

## 10. Errors and request limits

| Status | Code | Meaning |
|---|---|---|
| 400 | `LENGTH_MISMATCH` | no `Content-Length`, or another length than planned |
| 404 | `UPLOAD_NOT_FOUND`, `OBJECT_NOT_PLANNED`, `OBJECT_NOT_FOUND` | |
| 409 | `QUOTA_EXCEEDED` | with `required_bytes` and `available_bytes`; nothing was reserved |
| 409 | `PLAN_MISMATCH` | the object is planned in this upload with other values |
| 409 | `REFERENCE_UNKNOWN` | a declared reference is neither stored nor planned before it |
| 409 | `REFERENCES_MISSING` | an object arrived before one it refers to |
| 409 | `UPLOAD_CLOSED`, `UPLOAD_TOO_LARGE` | |
| 409 | `MANIFEST_NOT_STORED`, `REFERENCE_MISMATCH`, `VERSION_EXISTS` | commit |
| 409 | `OBJECT_BUSY` | the object is being purged; `Retry-After` |
| 410 | `OBJECT_LOST` | |
| 422 | `HASH_MISMATCH` | the bytes are not the planned ones |
| 507 | `STORAGE_UNAVAILABLE` | operational reserve reached, or the storage cannot be written |

A request body is at most 64 KiB unless the route says otherwise: 1 MiB for
plan and commit, the planned length for an object. The hosting diagnostics
fail when PHP's `post_max_size` is below the largest object.

## 11. The client

What `bakkit-agent` does with these routes, as far as another client has to
do the same to be safe:

- An upload's objects are planned in batches of at most 256 objects, 8192
  references and about 8 MiB of ciphertext, children before parents, and
  only objects answered `upload` are sent. The batch bounds the client's
  memory whatever the size of the file.
- Every route here can be sent twice. A request that meets `401` is repeated
  once under a new session; one that meets a connection failure, a `5xx`
  other than `507` or `OBJECT_BUSY` is repeated twice. An answer that stops
  arriving in the middle of its body is a connection failure. Any other
  answer is final.
- A version whose manifest is lost or does not open is listed as unreadable
  and does not stop the catalog from loading: backup of the files that are
  there and restore of everything else go on, and a restore names what it
  could not read. The next backup stores such a file as a new file, because
  its path was in the lost manifest; the unreadable version stays the last
  one of the old file ID, so a restore keeps naming it. Its owner can ask
  for the removal of that version (ADR 0010, section 3).
- A path holds one file. When the latest versions of several file IDs name
  the same path (the old manifest of the case above can be read again), the
  one committed last is the file: restore writes that one, and the next
  backup commits a tombstone for each of the others.
- One commit carries at most 256 versions; a backup of more files is several
  uploads, and an error leaves the earlier ones committed. An upload that
  will not be committed is aborted so that its reservations are free at once.
- A commit whose objects outgrow one upload ID (the client changes at 90000
  objects) goes on under a new ID and commits under the last one. The
  earlier IDs stay open until then, because an open upload is what keeps
  the orphan collector from objects no version refers to yet; they expire a
  day after their last object, so a single commit that takes much longer
  than a day can lose such objects and has to be run again.
- A file whose kind, size, modification time and mode are those of its
  latest version is not read again.
- A tombstone is committed for a file of the latest catalog that the walk
  did not find, and only when every directory of the root could be listed
  and every link in it read. A directory that cannot be read says nothing
  about the files in it.
- A root in which the walk finds nothing while the catalog has files for it
  is what a drive that is not mounted looks like. No tombstone is committed
  then unless the caller states that the files are gone (`bakkit backup
  --empty-is-deleted`).
- A restorer compares `D(manifest)` of what it decrypted with the version's
  `reference_digest` and reports a difference (section 6).

Limits of format v1 that show here: a root has an ID and no name, so a
restore names each root's directory by the ID; empty directories are not
recorded; a file name that is not UTF-8 is not backed up and is reported;
a restored symbolic link has its target and not its original time.
