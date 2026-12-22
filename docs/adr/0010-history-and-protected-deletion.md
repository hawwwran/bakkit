# ADR 0010: History, protected deletion and account closure

Status: accepted (2026-12-03), with the retention policy of section 2
implemented and switched off until gate G1 is settled. Normative for the
server's lifecycle code (`server/src/Lifecycle`), its cron run, the routes of
section 12, `bakkit-protocol` and the agent's use of them. Builds on
[ADR 0008](0008-accounts-keys-signed-messages-roles.md) (management
operations) and [ADR 0009](0009-uploads-commits-storage-quota.md) (objects,
versions, accounting, the reconciler).

## 1. What is protected

Everything a commit ever made recoverable: the version's row, its manifest,
the chunk lists and chunks the manifest reaches, and the repository's
recovery envelope and keys. None of it is removed by a request. A request can
at most start a delay that the server measures with its own clock and its own
configuration; the removal itself is done later by cron, after it has looked
at the deadline again.

The delay is `deletion_protection_days` (14 to 30, default 30). It is not
the retention horizon of section 2, which happens to be 30 days too.

Four things can start it:

| Start | Covers | Section |
|---|---|---|
| the retention policy drops a version from the normal history | that version | 2 |
| the owner asks for the removal of a version | that version | 3 |
| the owner schedules the account's closure | the whole account | 6 |
| the administrator resets a claim | the old owner's repository | 7 |

The exception plan section 8.1 allows is unchanged from ADR 0009: an object
that no version ever referred to, left by an upload that was never
committed, is removed by the reconciler after 24 hours. Section 4 says how
the two are kept apart.

The server's administrator can delete files and rows by hand, and a host that
is compromised can too. The delay protects against a stolen client key and
against a client's own mistakes for as long as the server runs this code. It
is not immutable storage.

## 2. The normal history (retention)

DRAFT, gate G1: fixed windows as below, or a rolling 24 hours. The policy is
implemented and tested as written here, and it does nothing unless the
configuration says `'retention' => ['enabled' => true]`. With it off, which
is the default, every version stays retained until its owner asks for its
removal.

Parameters, fixed in the code and reported by `GET .../lifecycle`: N = 10
versions, W = 24 hours, D = 30 days. A repository's windows are counted from
the time the repository was created: `window(t) = floor((t - created) / W)`.
`t` is the server's time of receipt of the commit and says which window a
version belongs to; `commit_seq` orders the versions, as it does for a
restore, so "last" below always means the highest commit number. Client clocks, file times and client
settings are not inputs, and the policy looks at one file's versions at a
time, so nothing that happens to another file changes the outcome.

The normal history of a file is the union of

1. the last N versions received in the current window;
2. the last version of every earlier window that is not older than D;
3. the anchor: the last version received D ago or earlier;
4. the latest version, however old;
5. for a deletion (tombstone) not older than D: the last content version
   before it.

A version whose removal the owner asked for is no candidate for any of the
five, and the policy looks for the next one: asking for the removal of the
anchor makes the version before it the anchor. A file that consists of
nothing but a tombstone older than D leaves the history altogether, since
the file is gone either way.

A fixed window cuts at the same hour every day. Ten changes at 23:50 and ten
at 00:10 are two windows, so after midnight one of the first ten is left and
all of the second ten; a rolling window would keep the last ten of the
twenty. Test R06 pins this difference.

Cron reviews the files of active accounts in bounded batches with a cursor.
An account the configuration does not list is passed over here, and no
removal of it begins (ADR 0008, section 1).
A version that is retained and no longer in the normal history becomes
pending (section 3) with the reason `retention`, or `source_deleted` when
the file's latest version is a tombstone. A pending version that the history
needs again becomes retained. The one way that happens is that the owner
asks for the removal of the version that had taken its place, and the
request makes it retained in its own transaction, so that it does not
depend on a retention run arriving before its deadline. Each file is decided from its rows and
the clock alone, inside one transaction per repository under the account's
lock, so a run that stops anywhere is continued by the next one and a
deadline that was written is never written again.

Nothing in this section removes anything. Leaving the normal history is the
beginning of the delay, not the end of the version: after a burst of a
hundred changes the history shows eleven versions and the server still holds
all hundred and one for `deletion_protection_days`.

Removing a watched folder from a client commits nothing and schedules
nothing. Only a committed tombstone says that a file was deleted.

## 3. Version states

```
retained --schedule--> pending --deadline passed, decided by the collector--> purging --> (row removed)
                          |  ^
                    recall|  |release, when the policy does not keep the version
                          v  |
                         held --release, when the policy keeps it--> retained
```

| State | Listed and readable | Leaves by |
|---|---|---|
| `retained` | yes | retention, or the owner's request |
| `pending` | yes, with `reason` and `eligible_at` | recall; retention when the history needs it again; the collector after `eligible_at` |
| `held` | yes | the owner's release only. Retention does not touch a held version |
| `purging` | no | the collector finishing its work. Nothing brings it back |

When a version becomes pending the server writes, in one statement, the
reason, `requested_at` (its clock), the delay in days as configured then and
`eligible_at = requested_at + delay`. No request carries a time or a delay.
`deletion_generation` counts every change of state, and each change names
the state it expects, so a job that read an older state changes nothing.

A deadline that is written is not moved earlier by anything. The collector
additionally requires `requested_at + (the delay configured now)` to have
passed: lowering `deletion_protection_days` leaves established deadlines as
they are, and raising it extends them.

The owner's operations (section 8):

| Operation | On `retained` | On `pending` | On `held` | On `purging` |
|---|---|---|---|---|
| schedule removal | pending, reason `requested` | unchanged, same deadline | `VERSION_HELD` | `TOO_LATE` |
| recall | `VERSION_NOT_PENDING` | held | unchanged | `TOO_LATE` |
| release | unchanged | unchanged | retained when the policy keeps the version, otherwise pending with a full delay and the reason `released` | `TOO_LATE` |

With retention off the policy keeps every version, so a release always ends
in `retained`.

## 4. Collection

`Lifecycle\Collector`, run by cron, is the only code that makes committed
data unrecoverable. It works in three steps, each bounded per run.

1. **Decide.** For an active account that has pending versions past their
   deadline, in one transaction under the account's lock: stop if the
   clock guard has stopped removal (section 9) or the repository has an open
   lease (section 5); read the due versions again; set each to `purging`;
   mark their manifests as release candidates; record one event. This
   transaction is the point of no return. A recall takes the same lock, so
   it either finds the version pending and holds it with every byte in
   place, or finds it purging and answers `TOO_LATE`.
2. **Release objects.** A release candidate is removed when nothing refers
   to it any more: no stored object, no version that is not purging, no open
   upload. Under the locks of ADR 0009, section 5: the row becomes
   `purging`, then the file is removed, then the row, its edges and its
   charge, and what the object referred to becomes a candidate in turn. A
   candidate that a stored object or a version still refers to stops being
   one and stays; one that only an open upload stands in the way of is
   looked at again later. Three passes per run take a manifest, its chunk
   lists and their chunks.
3. **Forget.** The row of a purging version is deleted once its manifest is
   gone, under the account's lock. Its `commit_seq` is not given again:
   the repository counts its commits apart from the rows that exist, so
   `after=` and `--as-of` keep their meaning.

A chunk that two versions share is reached by the manifest of the one that
stays, so step 2 keeps it. Capacity is given back only after the file it
stood for is gone. Every unfinished state is a row that says so (`purging`),
and the next run, or another worker at the same time, continues from the
rows.

**Committed and never committed.** Every object has a flag `committed`, set
in the commit transaction for the manifest of each new version and
everything the manifest reaches. The reconciler of ADR 0009 collects only
objects without the flag. An object with the flag is removed only as a
release candidate, which is to say only because a version or a parent
object that needed it was removed on purpose by this collector. A committed
object that lost its references any other way, through damage to the
database for example, is left where it is.

Versions of an account whose closure is pending are not collected: closure
freezes the account (section 6).

## 5. Read leases

A restore or an export that takes hours must not lose a pending version in
the middle because its deadline passed. While a repository has an open
lease, step 1 of section 4 and the purge of section 6 do not begin for it.
Removal that has already begun is not stopped by a lease.

| Rule | Value |
|---|---|
| who may open one | a read session (a backup session includes it) |
| lifetime | 1 hour from opening or from the last renewal |
| greatest age | 72 hours from opening, whatever is renewed |
| at one time | 4 per account, then `TOO_MANY_LEASES` |

A lease that ran out cannot be renewed (`LEASE_NOT_FOUND`): removal may have
begun in the gap, and the client opens a new one and finds out from the
version list what is still there. Opening and renewing take the account's
lock, so a lease is either there before the collector looks or opened
after it has decided. The answer carries `lifetime_seconds` beside
`expires_at`, for a client whose clock is not the server's.

A lease is per repository, not per version: one open lease delays every
removal in the repository. The bounds are on one lease. Whoever holds the
read key can open the next one and so keep removal waiting for as long as
they go on asking; what that costs is the account's own quota. A client
that went away holds removal back for an hour.

## 6. Account closure

```
active --schedule--> closure_pending --delay over, decided by the collector--> purging --> closed
                          |
                          +--cancel--> active
```

**Scheduling** (operation 3 of ADR 0008) in one transaction under the
account's lock: every device key is revoked and every device session
deleted, every open upload is closed and its reservations released, and the
account gets a closure generation and `eligible_at = now + delay`. A commit
takes the same lock, so it is either complete before the closure and
protected by it, or refused after it.

**While it is pending** nothing of the account changes: retention passes the
account over, the collector collects none of its versions, enrollment and
the three version operations are refused with `ACCOUNT_STATE_FORBIDS`. The
recovery envelope is served, read sessions open, every retained, pending and
held version is listed and readable. A second request to schedule is
refused and leaves the first deadline. Recalling one version does not undo a
closure, so the owner cancels the closure first and recalls then.

**Cancelling** (operation 4) returns the account to `active` with its
history as it was. Held versions are held, retained ones retained. A pending
version whose own deadline passed while the closure was pending gets a full
new delay from the moment of the cancellation, so nothing is removed the
moment the account is active again. Device keys stay revoked.

**The purge begins** when all of these hold, checked under the account's
lock: the closure's deadline has passed, under the delay as configured now
if that is longer; no pending version has a later deadline of its own; the
repository has no open lease; the clock guard has not stopped removal. Then
the account and its repository become `purging`, every version becomes
`purging` whatever it was (held ones included: a closure is the owner's
decision about the whole account), sessions and leases are deleted. From
here on cancelling answers `TOO_LATE` and nothing is readable.

Objects are removed manifests first, then chunk lists, then chunks, so that
no stored object ever refers to one that is gone. When the last object is
gone, one transaction removes the version rows, the keys, the upload
records and the repository's directory, and marks the repository `purged`
without its envelope. The account becomes `closed`: no repository, no claim
data, no secrets. What stays is the account's row with its ID, epoch and
generation, the purged repository's ID so that it cannot be claimed again,
and one event that says the account was closed.

A closed account is not claimable. The administrator makes it claimable
with `php bin/admin.php reset-claim HANDLE --yes`, which raises the epoch
and removes the event that said the account was closed, so that the next
owner does not read it. A reset while the purge is under way frees the
alias and does not stop the purge: the repository stays `purging`, gets no
new delay, and is finished like a quarantined one.

## 7. Quarantine after a claim reset

A claim reset (ADR 0008, section 8) retires the old owner's repository. From
M4 on it also writes `purge_eligible_at = now + delay` for it. Until then
the repository's objects stay on disk, charged to the account (they are the
`other_bytes` of section 11), and no route serves them: the new claimant's
keys belong to another repository, and the retired envelope is not served.
After the deadline the collector purges the repository as a whole, the way
section 6 describes for the objects, and records it.

There is no command that undoes a reset or gives the old owner a way back in
during the quarantine. Plan section 4.2 asks for one of the two; see
section 15.

## 8. Signed operations

Three operations join the four of ADR 0008, section 6, with the same
message layout:

| Operation | `parameters` |
|---|---|
| 5 schedule removal | `u64 generation ‖ fixed[16] version_id` |
| 6 recall version | `u64 generation ‖ fixed[16] version_id` |
| 7 release hold | `u64 generation ‖ fixed[16] version_id` |

Each is signed with the management key over a fresh challenge and names the
one version it is for; the server verifies the signature before it looks at
the version. A proof for one version or one operation is not valid for
another, and none carries a time, a delay or a request to hurry.
`fixtures/protocol/signed-messages-v1.json` has a signed example of each,
checked by the Rust client and by PHP.

Device keys and the read key cannot sign operations. No route removes
anything at once, and none changes the policy.

## 9. The clock guard

Every deadline is measured with the host's clock. A clock set a month ahead
by mistake would make everything pending look due.

Each cron run compares the clock with the mark the previous run left. If it
moved forward by more than 24 hours, retention and collection stop and stay
stopped, across runs, until the administrator has checked the host's date
and run `php bin/admin.php accept-clock --yes`, or uploaded it as a request
for the cron address (ADR 0014, section 4a). A host that was down for
more than a day stops the same way, because the two cannot be told apart
from inside; the cost is a later removal.

A clock that went back does not move the mark, and the mark is the floor of
every deadline: `requested_at` and `eligible_at` of a version, a closure and
a quarantine are written from the later of the clock and the mark. A host
that runs for a while with its clock behind therefore writes no deadline
that is already over when the clock is right again.

While removal is stopped the API works as before: versions can be
scheduled, recalled and released, a closure scheduled and cancelled.
`GET .../lifecycle` reports `removal_suspended`, and the hosting diagnostics
fail their `removal` check with the reason. The public health route does
not report it, since nothing is unreadable.

The guard catches a step between two cron runs. A clock that is wrong from
the first run on, or that drifts by less than a day per run, is not caught.
Times of receipt are not floored: commits taken while the clock is behind
fall into earlier retention windows than they should, which changes which
of them the policy keeps as checkpoints and never the latest version.

## 10. Events

Changes are recorded in the transaction that makes them, for clients to
read when they next connect (`GET .../events?after=`). The server sends
nothing by itself, so a user who is offline for longer than the delay is
not told in time. This is stated in the documentation and not papered over.

| Kind | Written when |
|---|---|
| `versions_scheduled` | a retention run made versions pending: one event per run, repository and reason, with the count and the deadline |
| `versions_restored` | a retention run made pending versions retained again |
| `removal_requested`, `version_recalled`, `hold_released` | the owner's operations, with the version |
| `versions_collected` | the collector began to remove versions, with the count |
| `closure_scheduled`, `closure_cancelled` | with the deadline |
| `purge_started`, `repository_purged`, `account_closed` | sections 6 and 7 |
| `repository_quarantined` | a claim reset, with the deadline |

A client is served the events of its account and of the account's current
repository, at most 200 per page. When a repository has been purged its
events are deleted, except the line that says so. An event points at a change; what counts
is the state of the versions and of the account.

`GET .../lifecycle` says how far the record goes: `last_commit_seq`, the
last commit number the repository gave out, collected or not, and
`last_event_id`, the newest event the list serves. A device that committed
or read further knows the server went back (ADR 0011, section 10).

## 11. What the bytes are kept for

`GET .../lifecycle` splits the account's `stored_bytes` four ways. Versions
share objects, so every stored object is counted once, under the strongest
reason any version that reaches it gives: retained before held before
pending.

| Field | Objects |
|---|---|
| `retained_bytes` | reached by a retained version |
| `held_bytes` | reached by a held version and by no retained one |
| `pending_bytes` | reached by pending versions only |
| `other_bytes` | reached by no listed version: an upload not committed yet, objects on their way out, a repository in quarantine |

The four add up to `stored_bytes`, which is what the quota is compared
with. Pending, held and frozen data is charged like any other. A full quota
refuses new reservations and nothing else: recall, release, cancelling a
closure, leases and reading do not go through the quota check, and nothing
is collected earlier because an upload would otherwise not fit.

## 12. Routes and errors

| Route | Authentication |
|---|---|
| `POST /api/v1/accounts/{account_id}/versions/{version_id}/removal` | management signature, operation 5 |
| `POST /api/v1/accounts/{account_id}/versions/{version_id}/recall` | management signature, operation 6 |
| `POST /api/v1/accounts/{account_id}/versions/{version_id}/release` | management signature, operation 7 |
| `GET /api/v1/accounts/{account_id}/lifecycle` | read session |
| `GET /api/v1/accounts/{account_id}/events` | read session |
| `POST /api/v1/accounts/{account_id}/leases` | read session |
| `POST /api/v1/accounts/{account_id}/leases/{lease_id}/renew` | read session |
| `POST /api/v1/accounts/{account_id}/leases/{lease_id}/release` | read session |

`GET .../versions` (ADR 0009) lists retained, pending and held versions with
`state`, `reason`, `eligible_at` and `deletion_generation`, and no purging
ones. The answer to a scheduled closure carries `closure_generation` and
`eligible_at`.

| Status | Code | Meaning |
|---|---|---|
| 404 | `VERSION_NOT_FOUND` | the repository has no such version, or its row is gone |
| 409 | `VERSION_HELD` | removal of a held version; release it first |
| 409 | `VERSION_NOT_PENDING` | recall of a version of the normal history |
| 409 | `TOO_LATE` | the removal of the version, or of the account, has begun |
| 409 | `ACCOUNT_STATE_FORBIDS` | among others: a version operation while a closure is pending |
| 409 | `TOO_MANY_LEASES` | |
| 404 | `LEASE_NOT_FOUND` | also for a lease that ran out |

## 13. The client

What `bakkit-agent` and the command line do with this, as far as another
client has to do the same:

- Deadlines are shown from `eligible_at` and counted down from the
  `server_time` of the status, never from the client's clock.
- A restore opens a lease before it lists the versions, renews it between
  files once half of `lifetime_seconds` is over, measured on a monotonic
  clock, and releases it at the end, also when it ends with an error. A
  lease the server no longer has is replaced by a new one. A restore
  without a lease, or with one that had to be replaced, still reads
  everything that is there and says in its report that it was not
  protected throughout. Renewal happens between files only, so one file
  that takes longer than the lease lasts is such a case.
- A file is unchanged when its kind, size, mode and modification time are
  those of its latest version. When only the time differs, the client reads
  the file and compares its SHA-256 with the manifest's: a file saved again
  with the content it had makes no version and sends nothing (R05). A
  changed mode is a version; its chunks are already stored. Until the
  background agent keeps local state (M5), such a file is read on every run.
- A file whose latest version is pending because its owner asked for the
  removal is backed up again on the next run: a version that is on its way
  out is no backup of the file as it is.
- The command line has `status`, `events`, `remove-version`, `recall`,
  `release`, `close-account --delay-days` and `cancel-closure`. They need
  the recovery words and nothing else, and `close-account` has to be given
  the server's delay, which is what the owner signs.

## 14. Upgrading from M3

Migration 4 makes every existing version `retained` and marks as committed
every object an existing version reaches. A closure that was pending before
the migration and a repository retired before it get the longest delay the
configuration allows, 30 days counted from the migration by the database's
clock: they had no deadline, and the migration must not make anything due.

## 15. Open

- Gate G1 (section 2). Until the owner confirms the windows, retention stays
  off and M4's pruning is exercised by tests only.
- Plan section 4.2 wants a way back for the old owner of a reset account
  during the quarantine, or a reversal by the administrator. Neither
  exists: the data is kept for the delay and then removed.
- A committed object that lost every reference through damage is kept
  (section 4) and is not reported anywhere yet. The scrub of plan section 13
  is the place for it.
- An API request that waits more than 30 seconds for the database's write
  lock (ADR 0015) answers 500 and is not retried by the server. Cron's
  next run continues where a run stopped.
- The due lists of closures and quarantines are read again in full inside
  the lock for the second look. That is fine for the handful of accounts a
  shared host carries and would have to become a single-row check beyond.
