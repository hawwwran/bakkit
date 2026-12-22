# Threat model

Status: the threat model MUST-13 asks for (`docs/requirements.md`, milestone
M9), checked against plan v0.4, the ADRs and the code as they were on
2026-12-07. The open questions at the end are the owner's to decide.

This document states what Bakkit protects, from whom, by which mechanism,
and where each protection ends. MUST-13 asks for exactly that: no claim of
absolute or whole-application post-quantum security, and the limits of a
compromised host stated honestly. It is not an audit, and it is not evidence
that the cryptography is implemented correctly (plan §0, §16).

References: "plan §N" is
`documents/bakkit-plan-v0.4-en/bakkit-plan/IMPLEMENTATION_PLAN.md`; "ADR
NNNN §N" is the decision record of that number in `docs/adr/`; file paths
are relative to the repository root.

Roles used below:

- **The owner**: the person who runs Bakkit, holds the recovery words and,
  on a personal server, also installs and administers the server.
- **The hosting administrator**: whoever controls the machine the server
  runs on. That includes the hosting company's staff, anyone with the
  hosting account's FTP or panel credentials, and any other program that
  runs as the same hosting user.
- **A device**: a desktop installation enrolled for an account, with its
  background agent (ADR 0011).

## 1. What Bakkit protects and what it claims

Bakkit protects the content and the names of the folders a user backs up,
and keeps every committed version recoverable for a delay the server
enforces. Confidentiality is the primary guarantee.

The claim, as plan §2.1 words it: **long-term backup confidentiality
designed to resist known classical and quantum attacks, subject to correct
implementation and secure client keys.**

The design assumes that an attacker can download the complete database,
every ciphertext object and the recovery envelope, and keep them
indefinitely. Confidentiality must not depend on download authorization, an
obscure alias or transport encryption alone (plan §2.1).

It rests on symmetric cryptography only:

- Every secret that protects content is 32 bytes from the operating system's
  or the browser's CSPRNG (ADR 0007 §3), or is derived from one with
  HKDF-SHA-256 (ADR 0007 §4).
- Chunks, manifests and chunk lists are encrypted with AES-256-GCM with the
  full 16-byte tag, under one key per object (ADR 0007 §4, §5).
- The four repository secrets are kept in a recovery envelope, encrypted
  with AES-256-GCM under a key that Argon2id derives from the 256-bit
  recovery secret (ADR 0007 §8).
- No data key and no recovery word is ever sent to the server, and no secret
  is wrapped with RSA or elliptic-curve key exchange (plan §2.1, MUST-11).
  TLS carries ciphertext; confidentiality does not depend on it.
- Primitives come from maintained libraries. Bakkit defines how their inputs
  are built and no primitive of its own (ADR 0007, introduction).

Not claimed:

- That decryption is impossible. Future cryptanalytic advances cannot be
  ruled out (plan §2.1).
- That the whole application is post-quantum. Claims, sessions, commits and
  management operations are authenticated with Ed25519, which is not
  post-quantum (plan §2.1, ADR 0008, ADR 0009 §6). Post-quantum
  authentication and TLS are out of scope for version 1 (plan §1).
- That Argon2id gives a post-quantum guarantee. It makes each guess of the
  recovery secret expensive and adds no entropy; the envelope is as strong
  as the 256 bits of the recovery secret (ADR 0007 §8, plan §2.1).
- That a later change of algorithm protects ciphertext an attacker has
  already copied (plan §2.1). A copy taken today stays under format v1 for
  as long as it exists.
- That the server learns nothing. It sees sizes, times, counts and
  relationships (section 4, plan §2.2).
- That backups stay available. The server is relied on for availability, and
  no second copy is promised (plan §2.2).

## 2. Assets

- **Content and names.** File content, and inside the manifests the relative
  paths, file kind, mode, modification time, size, the SHA-256 of the whole
  file and symlink targets (ADR 0007 §7). Roots have no name on the server;
  only the device knows which folder a root is (ADR 0013 §3).
- **The recovery words.** 24 words of the BIP-39 English list that encode 32
  bytes of CSPRNG output, 256 bits of entropy (ADR 0007 §8). They are made
  on the device and shown once, before the claim is sent; the device does
  not keep them (ADR 0011 §4, §5).
- **The repository secrets.** `content_master` (the input of every object
  key), `dedup_key` (chunk IDs), and `read_auth_seed` and
  `management_auth_seed`, the Ed25519 seeds of the read and management
  credentials (ADR 0007 §3). The server holds them only inside the envelope,
  which it serves to anyone who asks, by design (ADR 0008 §7).
- **Device keys.** Each device has its own Ed25519 signing key and also
  holds `content_master` and `dedup_key`, together in the vault, encrypted
  under a key derived from the Secret portal's per-application secret (ADR
  0011 §4). The command line keeps its device key in a file of mode 0600, as
  a tool for tests and emergencies (ADR 0011 §4).
- **Read and management credentials.** Derived from the envelope wherever
  the words open it (ADR 0008 §2). Only the management credential can ask
  for the removal of a version, recall it, release a hold, close the
  account, or enroll and revoke devices; the desktop and the browser derive
  it for one request and drop it (ADR 0012 §3, ADR 0013 §2).
- **Session tokens.** 32 random bytes, valid for 15 minutes; the server
  stores their SHA-256 (ADR 0008 §5).
- **The server's database, storage and configuration.** The SQLite database,
  the ciphertext objects under `storage/`, and `config.php` with the
  `server_id` (ADR 0014 §3, ADR 0015).
- **Local state on a device.** `agent.db` records, for every backed-up path,
  its file ID, size, mode, modification time, content hash and commit
  number, and holds the queue and the spool's index (ADR 0011 §3). The spool
  holds sealed objects only (ADR 0011 §9).
- **Availability of the backups.** Depends on the host keeping the database
  and the objects (plan §2.2).
- **The history and the deletion delay.** A committed version stays
  recoverable until a removal has waited `deletion_protection_days` (14 to
  30, required in the configuration, 30 in its example), measured by the
  server's clock, and the server's collector has carried it out (ADR 0010
  §1, §3, §4).

## 3. Adversaries and trust boundaries

Trust boundaries:

- The owner's devices are trusted with the secrets. A compromised device
  gives away what it holds (section 3.5).
- The server is untrusted for confidentiality, and trusted for availability
  and for enforcing the deletion delay (plan §2.2).
- The recovery page is code the server delivers, so it is exactly as
  trustworthy as the server at the moment it is loaded (ADR 0013 §2).
- The network is untrusted.
- The desktop program is trusted through the signature of its Flatpak
  repository, independently of the backup server (ADR 0014 §5).

| Adversary | Reads content | Destroys or withholds | Main limit |
|---|---|---|---|
| Copy of the whole server | no, without the words or a device's keys | no | metadata; a copy outlives every deletion |
| Network attacker | no | blocks traffic | metadata; a live TLS break means a malicious page |
| Hosting administrator | no | yes, the delay included | can serve a malicious recovery page |
| Malicious recovery page | yes, once the words are typed | yes | browser recovery trusts the delivered page |
| Compromised device | yes, every version of the repository | adds versions; removes nothing, unless retention is on | its keys cannot be replaced |
| Thief of the words | yes | yes, after the delay | same power as the owner |
| Another account | no | shares capacity and limits | shared resources |
| First claimant | nobody else's data | takes a vacant account | the remedy needs the administrator |
| Supply chain | depends on what is compromised | depends on what is compromised | signed and pinned, not reviewed |
| Future quantum attacker | no | can forge authorizations | authentication is not post-quantum |

### 3.1 Someone who copies the whole server and keeps it

Can do: read every row and file (envelopes, ciphertext, the reference graph,
sizes, times, public keys and commit signatures) and keep them for attacks
at any later time. A web server that publishes the base by mistake hands out
the same: gate G2 records a host where only an `.htaccess` keeps the base
private. So does a backup of the server that leaks (`docs/deploy.md`).

What Bakkit does:

- The four repository secrets exist on the server only inside the envelope,
  and every object key derives from `content_master` (ADR 0007 §9). Test C12
  checks that a copy of the whole server holds no client secret; it shows
  the separation of keys, not the strength of AES (ADR 0007 §9, MUST-12).
- The envelope's key comes from Argon2id over the 256-bit secret (64 MiB, 3
  iterations, parallelism 1) with a fresh salt and nonce on every wrap. Its
  associated data binds account, repository, epoch and the KDF parameters
  (ADR 0007 §8).
- Chunk IDs are HMAC-SHA-256 under the client-only `dedup_key`, so the IDs
  do not reveal whether an account holds a known file, and two accounts
  never share IDs (ADR 0007 §2).
- Session tokens are stored as hashes only (ADR 0008 §5).

What remains:

- The metadata of section 4.
- A copy outlives everything that happens on the server later. A removal, a
  closure or a purge does not reach it.
- Whoever later obtains the words, or the vault keys of any device, opens
  the copy, including versions removed on the server since. Changing the
  words would not help: an old envelope and the old words still open the
  same secrets (ADR 0007 §8). Bakkit offers no operation that replaces the
  repository's secrets; the server has no route for it
  (`server/src/App.php`).
- A future break of AES-256-GCM or of the SHA-256 based derivations would
  expose the copy.

### 3.2 A network attacker, including one who records now and decrypts later

Can do: watch, block, delay and record traffic between devices or browsers
and the server.

What Bakkit does:

- A server address must be `https`. Plain `http` is accepted only for a
  loopback host with an explicit development switch, and an address with
  credentials, a query or a fragment is refused (ADR 0006,
  `crates/client/src/server_url.rs`).
- The native client never follows a redirect (ADR 0006). In the browser, the
  page's policy `connect-src 'self'` keeps every request on the server's
  origin, and an answer whose URL is not the one asked for is refused (ADR
  0013 §1).
- A session signature answers a single-use challenge that expires after 120
  seconds and is bound to server, account, repository, epoch, key and scope
  (ADR 0008 §4, §5). A management operation also binds the operation, its
  target and the account's generation (ADR 0008 §6, ADR 0010 §8).
- The words never cross the network. A device makes and uses them locally
  (ADR 0011 §5); the page hands them to its worker (ADR 0013 §2).

A recording decrypted years later, by whatever means, yields ciphertext
objects, the public envelope, public keys, signatures over spent challenges,
tokens that expired after 15 minutes, and the metadata of section 4 with
client addresses and times. None of it opens content without the words or a
device's keys (plan §2.1).

What remains:

- Metadata, including timing and volume.
- Blocking stops backups. A device captures changed files into its spool, 1
  GiB by default, and reports the versions it could not capture (ADR 0011
  §9).
- An attacker who defeats TLS while the user is connected, for example with
  a wrongly issued certificate, can deliver a recovery page of their own and
  is then the adversary of section 3.4.
- A device compares the `server_id` of the capabilities document with the
  one recorded at setup (`crates/agent/src/agent.rs`, `open_server`). The
  `server_id` is public, so this catches a mix-up of servers, not an
  impostor.
- The page's engine refuses a plain `http` address that is not loopback
  (`crates/wasm/src/recovery.rs`), but that check runs inside the page that
  was delivered. The shipped `.htaccess` and nginx rules set no
  `Strict-Transport-Security` header (`packaging/server/htaccess`,
  `docs/deploy.md`), so whether the page arrives over HTTPS depends on the
  address the user opens.

### 3.3 The hosting administrator, or anyone who controls the server's files

Can do everything of section 3.1, and also:

- delete or change files and rows, which bypasses the deletion delay (plan
  §2.2, ADR 0010 §1);
- roll the database and storage back to an older state, which replays older
  valid objects and an older version list;
- withhold objects or deny service;
- change the configuration or the PHP code, reset claims with
  `bin/admin.php`, and move the host's clock;
- replace the recovery page (section 3.4).

PHP runs as the user that owns the files (`docs/deploy.md`, ADR 0015). Any
other program that runs as that hosting user, such as another web
application on the same hosting account, has the same power over Bakkit's
files.

Cannot:

- read content or names without the words or a device's keys (section 3.1);
- make an object that verifies: the associated data of every object binds
  format, account, repository, type, ID, compression and lengths (ADR 0007
  §5);
- sign as any of the owner's keys, since private keys are never on the
  server (ADR 0008 §2, plan §2.1);
- make an envelope that the owner's words open to other secrets (ADR 0007
  §8).

What Bakkit does:

- Storage 0700, the database directory 0700 with its file 0600, `config.php`
  0600, all outside the published directory; `doctor --url` checks that none
  of them can be fetched (ADR 0014 §3, ADR 0015 §1,
  `server/src/Diagnostics/WebChecks.php`).
- A lost object is reported, not hidden. Reads answer `410 OBJECT_LOST`, the
  reconciler records the object as missing (ADR 0009 §7, §8), and an export
  names every file it could not read whole and never calls such an export
  complete (ADR 0013 §4). A client that backs the file up again stores the
  object anew (ADR 0009 §7); the agent does that only when the file changes,
  so until then the object stays lost.
- A forward jump of the clock by more than 24 hours between two cron runs
  stops retention and removal until the administrator confirms the date (ADR
  0010 §9).

What remains:

- The deletion delay is not immutable storage (plan §2.2, ADR 0010 §1).
- The clock guard does not catch a clock that is wrong from the first run,
  or one moved by less than a day per run (ADR 0010 §9).
- Availability rests on the host. There is no second copy (plan §2.2).
- A fresh client cannot detect a rolled-back or shortened version list
  (section 5).

### 3.4 A server that delivers a malicious recovery page

Who: the hosting administrator, anyone who can write into the published
directory, or a network attacker who defeats TLS while the page loads.

Can do: the page, its worker and its WebAssembly come from the server.
Replaced code receives the words when they are typed, derives every key, and
can read, export, remove, close and enroll in the owner's name. It can send
decrypted content anywhere. The Content-Security-Policy comes from the same
server (`packaging/server/htaccess`), so it restrains an honest page, not a
malicious one.

What Bakkit does: it does not claim protection here. ADR 0013 (Consequences)
states it directly: "The words typed into a page are as safe as the server
that delivers the page. This cannot be fixed in the page." WebAssembly, CSP
and HTTPS do not remove the risk of a malicious server (plan §2.2). The page
says where it comes from and that it should be used with a server and a
device the user trusts (ADR 0013 §2). What its policy and its DOM-only
rendering do protect against is hostile names and files inside a backup (ADR
0013 §3).

The stronger path is the desktop program (plan §2.2). It is installed from
the signed Flatpak repository, not from the backup server, and no server
delivers code to it (ADR 0014 §1, §5). Words typed into its window open the
envelope and sign on the device (ADR 0011 §5, ADR 0012 §3). A compromised
server can still withhold or roll back data (section 5); it cannot obtain
the words through the desktop program.

What remains: recovery in a browser needs trust in the server at that
moment. Words typed into a malicious page are stolen words (section 3.6).

### 3.5 A compromised or stolen client device

What a device holds: the vault with its device key, `content_master` and
`dedup_key` (ADR 0011 §4); `agent.db` with the plaintext paths, sizes, times
and content hashes of the files it backed up (ADR 0011 §3); the spool's
sealed objects (ADR 0011 §9). It does not hold the read key, the management
key or the words (ADR 0011 §4).

Can do:

- Read its own secrets (plan §2.2). The vault opens with the secret the
  Secret portal hands out from the user's keyring (ADR 0011 §4), so whoever
  controls the user's session while the keyring is unlocked, or can unlock
  the keyring, should be assumed to have the vault's keys.
- Decrypt everything. `content_master` is the repository's single content
  key (ADR 0007 §4), so these secrets open every version of every device of
  the account, past and future. While the device key is active it opens read
  sessions (ADR 0008 §2) to download them.
- Submit harmful new versions: other content, versions for any root or file
  of the repository (the server does not tie roots to devices:
  `server/src/Storage/Uploads.php`, `commit`), tombstones that make files
  look deleted in the current tree, hostile names, and enough data to fill
  the quota.
- Keep read leases open, which holds removal back (ADR 0010 §5).
- On a stolen device whose disk can be read, `agent.db` gives away the
  names, sizes and times of the backed-up files without any key, unless the
  disk is encrypted, which is outside Bakkit.

Cannot: schedule a removal, recall, release a hold, close the account, or
enroll or revoke a device (ADR 0008 §2, ADR 0010 §8, ADR 0011 §4). With
retention off, a copied state directory or a window left open cannot
remove anything (ADR 0012 §3).

With retention on, a device removes through the policy what it cannot ask
to remove (ADR 0010 §2). A tombstone takes a file's content out of the
normal history 30 days after it, and a flood of new versions pushes older
ones out of the windows. What leaves is pending for
`deletion_protection_days` and then collected, all without the words; the
owner sees it as versions leaving and can recall them until then.

What protects existing data:

- Immutability. Nothing replaces ciphertext under an existing ID (ADR 0009
  §4, MUST-19), and a committed version stays until a removal, or with
  retention on the policy, makes it pending.
- Retention. With retention off, the default until gate G1 is settled,
  nothing a device does makes an existing version pending (ADR 0010 §2).
  With retention on, versions that leave the normal history are pending and
  readable for `deletion_protection_days`, and the last content before a
  tombstone stays in the normal history for 30 days after it (ADR 0010 §2,
  §3).
- Delayed collection. Only the collector makes committed data unrecoverable,
  only after the deadline, and it checks the deadline again under the
  account's lock (ADR 0010 §4).
- Revocation and closure. Revocation with the words deletes the device's
  sessions and challenges at once (ADR 0008 §6). Scheduling closure revokes
  every device key, and cancelling it re-enables none (ADR 0008 §6, ADR 0010
  §6).
- Hostile names. Restore refuses traversal, absolute paths, NUL and symlink
  escape (ADR 0007 §7, MUST-61), and the page shows names as text only (ADR
  0013 §3).

What remains:

- Revocation ends the device's access to the server, not its knowledge of
  `content_master`. Plan §5 makes rotation after a compromise a separate
  explicit operation; Bakkit does not offer one (no route in
  `server/src/App.php`). Everything backed up later is under the same key.
  The only way to new secrets is a claim reset and a new repository (ADR
  0008 §8), which retires the old data after the delay (ADR 0010 §7).
- Erasing keys from memory is best effort, without a claim of protection
  from a compromised operating system (plan §5). The recovery words typed
  into the desktop window pass through ordinary strings that are not wiped
  (ADR 0012, "Consequences and limits").
- A device's versions carry its key ID (ADR 0009 §1), which tells the owner
  which device made them, but the version list a reader sees is the server's
  word (section 5).

### 3.6 A thief of the recovery words

Can do: with the words, the server's address and the alias, which is not a
secret (plan §4.1), the thief opens the public envelope and holds everything
the owner holds: the content keys, the read key and the management key (ADR
0008 §2). They can read and export everything, enroll a device of their own,
revoke the owner's devices, schedule the removal of versions, release holds
and schedule the account's closure. With any old copy of the server (section
3.1), the words open that copy too.

What Bakkit does: no operation removes anything at once. Every removal and
every closure waits `deletion_protection_days` by the server's clock, and no
request shortens a deadline (ADR 0010 §1, §3). Until the collector begins,
the owner can recall a pending version and cancel a closure (ADR 0010 §3,
§6). The changes are recorded as events and shown on the desktop as banners
and notifications (ADR 0010 §10, ADR 0012 §4, §7).

What remains:

- The thief and the owner have the same power and can undo each other's
  operations; each round restarts a full delay (ADR 0010 §3). The delay buys
  time and nothing more.
- The server sends nothing by itself. An owner who does not look for longer
  than the delay is not told in time (ADR 0010 §10).
- A closure removes held versions as well (ADR 0010 §6).
- The owner cannot change or revoke the words. The way out is to export,
  have the administrator reset the claim (ADR 0008 §8) and claim again with
  new words. The old repository is removed after the delay, with no way back
  (ADR 0010 §7, §15).
- Copies taken before stay readable with the stolen words (ADR 0007 §8).

### 3.7 Another account on the same server

Can do: hold an account of its own, with sessions, uploads and reads of its
own.

What Bakkit does: a session is bound to its account, repository and epoch
(ADR 0008 §5). An object is served only from the session's repository, and a
reference to another repository's object is refused (ADR 0009 §2, §8). Each
repository has its own secrets; chunk IDs are keyed per repository, so two
accounts never share IDs or deduplicate against each other (ADR 0007 §2,
plan §6). The associated data of every object names its account and
repository (ADR 0007 §5).

What remains: accounts share the server's resources.

- The global storage limit, when one is set, and the operational reserve of the disk (ADR 0009
  §5). An account without its own `quota_bytes` may use all
  of it (`server/config/config.example.php`).
- One write lock for the whole database. A request that waits more than 30
  seconds for it answers 500 (ADR 0015 §2, ADR 0010 §15).
- The rate limit of the unauthenticated routes has a total of 600 requests a
  minute by default for all addresses together (ADR 0008 §9). Many
  addresses together can use it up and delay lookups, envelope fetches,
  challenges and session openings for everyone.
- Anyone can learn which aliases exist and whether they are claimed (ADR
  0008 §1).

Another program running as the same hosting user is not another account: it
is the hosting administrator of section 3.3. Other users of a shared host
are kept out by the file modes (ADR 0014 §3), as far as the host's own
isolation holds.

### 3.8 The first claim on a fresh installation

Can do: the first claim of a pre-authorized account needs no invite or
password (plan §4.2, ADR 0008 §3), and a lookup tells anyone whether an
account is still unclaimed (ADR 0008 §1). Whoever claims first owns the
account, with their keys and their envelope. A server without an `accounts`
entry has one implicit account with the empty alias, claimable from the
start (ADR 0008 §1, `server/src/Config.php`).

What Bakkit does: the claim is atomic, and of concurrent claimants exactly
one wins (ADR 0008 §3). Unknown aliases cannot create accounts (plan §4.2).
An account listed with `'claimable' => false` refuses every claim
(`server/src/Api/AccountApi.php`, `server/config/config.example.php`). The
claim route is rate limited (ADR 0008 §7). The owner accepts the risk that
someone else claims first, and an administrator can reset the claim (plan
§4.2).

The remedy is `php bin/admin.php reset-claim HANDLE --yes`. It revokes the
keys, deletes sessions and challenges, raises the epoch and returns the
account to unclaimed (ADR 0008 §8, `docs/deploy.md`). The intruder's
repository stays in quarantine for the delay, charged to the account as
`other_bytes`, and is purged afterwards (ADR 0010 §7, §11). On a fresh
installation the intruder gets nobody's data; after a reset of an account
that was in use, the retired envelope and objects are not served to the next
claimant (ADR 0010 §7).

What remains: the time between installation and claim is open to anyone who
finds the address. `reset-claim` comes from `server/bin/admin.php` or, on a
host without a shell, from a request the owner uploads for the cron address
(ADR 0014 §4a); no route offers it. A reset cannot be undone, so resetting
the wrong account loses its owner's data after the delay (ADR 0010 §7, §15).

### 3.9 Supply chain

What Bakkit does:

- Every toolchain, dependency, container image and CI action is pinned to an
  exact version, and nothing published less than 14 days before it was
  chosen is used, transitive dependencies included.
  `scripts/check-dependency-age` enforces this for `Cargo.lock`,
  `web/package-lock.json` and `server/composer.lock`, with one documented
  exception that has a review date (ADR 0002).
- The server has no run-time Composer dependency (ADR 0003). The page's only
  npm package is the TypeScript compiler, a development dependency
  (`web/package.json`).
- The Flatpak is built without network from vendored crates, the Rust
  toolchain archives pinned by SHA-256, and the runtime and SDK pinned by
  commit (ADR 0014 §5).
- The Flatpak repository and its summary are signed with the owner's release
  key, which is kept off the repository; its public half goes into the
  `.flatpakrepo` file users add. The verifier checks that a repository
  signed with another key is refused (ADR 0014 §5, §8; test P04).
- The program never downloads code and never writes into `/app`; updates
  come only through Flatpak (ADR 0014 §1, MUST-67). Git tags are not an
  installation trust mechanism (plan §14).
- The server ZIP is reproducible: two builds of the same tree are the same
  bytes (ADR 0014 §2). The cron address installs only a release the owner
  uploaded and named in `next`, after checking every file against the
  release's `SHA256SUMS` (ADR 0014 §4a).
- Third-party notices and SBOMs ship with the releases (MUST-07).

What remains:

- `SHA256SUMS` travels inside the release it checks. It catches an upload
  cut short, not one changed on purpose (ADR 0014 §4a). The ZIP itself
  carries no signature (`scripts/build-server-zip` and
  `.project-manager/release` make and publish none); the way to check its
  origin is to rebuild it from the tagged source and compare, which
  `scripts/rebuild-in-container --ref TAG --against ZIP` does in a pinned
  Debian container.
- A compromised build machine or Flatpak signing key produces a malicious
  program that Flatpak accepts as an ordinary update. It runs with the
  user's keyring and folder grants: it can read the vault, every backed-up
  folder and the words when they are typed, and send or upload anything.
- A compromised server release is the hosting administrator of section 3.3
  together with the malicious page of section 3.4.
- The age rule narrows the window in which a newly published malicious
  release could be picked up; it is not a review of the code. A malicious
  crate in the client has the client's access.

### 3.10 A future quantum attacker

Can do, assuming a quantum computer that breaks elliptic-curve cryptography:
derive Ed25519 private keys from the public keys stored on the server, and
sign as a device (open sessions, read ciphertext, upload, commit), as the
read key, or as the management key (remove, close, enroll, revoke). Break
the key exchange of recorded TLS traffic (section 3.2).

What Bakkit does: confidentiality depends neither on Ed25519 nor on TLS
(section 1). Forged management operations still wait out the delay (ADR 0010
§1).

What remains: the authentication of sessions and operations, and with it the
integrity of the account's lifecycle, is not post-quantum. ML-DSA and hybrid
signatures are not version 1 requirements (plan §0).

## 4. Metadata the server sees

Hidden from the server, inside authenticated encryption: file content, names
and relative paths, modes, modification times, symlink targets and the
whole-file SHA-256 (ADR 0007 §7, ADR 0009 §1), and the names of roots (ADR
0013 §3).

Visible to the server and to any copy of it:

- Per object: its type, ID, ciphertext length, the SHA-256 of the
  ciphertext, and the objects it refers to (ADR 0009 §1). The object's
  header carries the compression flag and `plain_len`, the plaintext length,
  in the clear (ADR 0007 §5): the exact plaintext length of every chunk and
  how well it compressed.
- Per version: version ID, file ID (the same across all versions of a file),
  root ID, content or deletion, manifest ID, reference digest, the
  committing device's key ID and signature, the commit number and the
  server's time of receipt (ADR 0009 §1).
- Derived from these: how many files each root has; how often and when each
  file changes; which files were deleted; which versions share chunks, and
  so roughly how much of a file changed; and the size of every file version,
  as the sum of its chunks' plaintext lengths. The sum is exact unless a
  chunk repeats inside a file, because the database keeps an object's
  references as a set (`server/migrations/0003_storage.php`); a server
  watching uploads also sees their order (ADR 0009 §2, §3).
- Per account: alias, account ID, repository ID, epoch and state, which a
  lookup gives to anyone (ADR 0008 §1, §7); the devices and their public
  keys; quota and use per category (ADR 0010 §11); the owner's operations
  and the closure, with their times (ADR 0010 §10); read leases, which show
  when restores and exports happen (ADR 0010 §5).
- Per request: the client's address and the time. Bakkit keeps the address
  only as an unkeyed hash, for rate limiting, until the first cron run once
  the following minute has ended too: about two minutes with cron every
  minute, longer with a panel that calls less often. It notes that this is
  not anonymous (`server/src/RateLimiter.php`). The web server's own logs,
  outside Bakkit's control, may keep addresses and request paths, which
  contain account, upload and object IDs (ADR 0008 §7, ADR 0009 §9).

Keyed chunk IDs keep the server from testing for a known file by its IDs
(ADR 0007 §2). The chunk lengths are another matter. Chunk boundaries come
from FastCDC with the fixed parameters of format v1 and no key (ADR 0007 §6,
`crates/core/src/chunking.rs`), so they depend on the content alone. Someone
who has a candidate file can compute its chunk lengths, compare them with an
account's, and so judge whether the account probably stores that file; the
more chunks the file has, the more reliable the judgment. This follows from
the format, as ADR 0007 §2 says (open question 3).

No claim of zero metadata leakage is made (plan §2.2).

## 5. Integrity, freshness and completeness

What a reader verifies:

- Every object: length bounds; then AES-256-GCM with the associated data the
  reader builds from the account, repository, type and ID it expects; then
  bounded decompression to exactly `plain_len`; then, for a chunk, the
  recomputed keyed chunk ID. No plaintext leaves before all four pass (ADR
  0007 §5).
- Every file: each chunk's length, the counts and totals of chunk lists, the
  size and the SHA-256 of the restored bytes. The file is written under a
  temporary name and published only after the last check (ADR 0007 §7,
  MUST-20).
- Every version record: the root ID and file ID the server lists must equal
  those inside the authenticated manifest (`crates/client/src/catalog.rs`,
  `open_record`).
- The reference digest: a restorer recomputes the digest of the objects a
  manifest needs and compares it with the version's `reference_digest`. A
  difference is reported, and an export marks the file
  `exported-record-mismatch` (ADR 0009 §6, ADR 0013 §4).

On the last point: the reader computes the digest from the authenticated
manifest and chunk lists, which gives the value the device signed, so a
digest the server changed is found without the signature. The reader does
not read the server's graph, the references its collector follows; a graph
changed behind an unchanged digest shows only once an object it let go is
missing. The signature itself, which the server verifies when the commit is
made (ADR 0009 §6), is kept with the upload and not handed to readers: a
version record carries the device's key ID and no signature
(`crates/protocol/src/storage.rs`, `VersionRecord`;
`server/src/Storage/Uploads.php`). So a reader cannot check that a
tombstone, or the device a version names, is what one of the owner's
devices sent (open question 2).

What a server can still do (plan §2.2):

- Withhold objects. A missing object shows as `OBJECT_LOST` or
  `OBJECT_NOT_FOUND`, its version as unreadable, and an export that needed
  it as not complete (ADR 0009 §8, §11; ADR 0013 §4). A version the server
  leaves out of its list altogether is invisible to a fresh client.
- Serve an older valid state. AEAD detects forged or damaged ciphertext; it
  cannot make the server supply every object. Authenticated history is not
  proof of freshness: the server can replay older valid objects and an older
  version list (plan §2.2).
- State things that carry no ciphertext. A tombstone has no manifest and
  needs no key, so the reader takes it from the server's record
  (`crates/client/src/catalog.rs`). The same holds for states, reasons,
  deadlines, times of receipt and the commit order.

Local checkpoints: plan §2.2 expects local last-seen checkpoints to detect
some rollback. A device keeps, for every path, the commit number of the
version it last committed, and the ID of the last event it read (ADR 0011
§3, `crates/agent/src/agent/engine.rs`). When the server reports newer
events, the agent reads the version list and backs up again every file whose
recorded version is no longer retained or held (ADR 0011 §10,
`versions_changed`). That repairs a lost or rolled-back version of a file
the device still has. The lifecycle status also says how far the server's
record goes; when it ends before the commit or the event this device last
made or read, or a commit is given a number the device had before, the
agent reports that the server went back (`server-went-back`) and backs up
again every file whose recorded version has a number after the server's
last (ADR 0011 §10). A deletion the server lost is not sent again, so a
restore brings that file back. The device cannot see a rollback to a point
after its own last commit and event, one that another device's commits
carried past them before it looked, history of other devices it never
read, or a server that states a record it does not have.

A fresh recovery client, in a browser or on a new device, has no external
checkpoint. It cannot prove that the server's list is complete or current
(plan §2.2). `complete` in an export's index means that every item of the
server's list was exported whole and nothing was left out (ADR 0013 §4), not
that the list is the whole history.

## 6. Operational guidance

- Keep the recovery words offline, on paper or another medium no network
  reaches. Type them only into the desktop program, or into the recovery
  page of a server you trust at that moment. The desktop asks for them for
  every removal, recall, release and closure (ADR 0012 §3).
- Claim a fresh installation at once, or list its account with
  `'claimable' => false` until the owner's device is ready
  (`server/config/config.example.php`). If a claim fails because the account
  is already claimed, reset the claim (`docs/deploy.md`) before backing
  anything up.
- When the server may be compromised, recover with the desktop program, not
  in a browser.
- Back up the server: the database (with `VACUUM INTO` or `.backup`),
  `config.php` and `storage/` together, from the same moment
  (`docs/deploy.md`). Keep that backup elsewhere and treat it like the
  server itself: it carries the same metadata and opens with the same words.
- Run `php doctor.php --url` after every installation and upgrade; every
  line must say `PASS`, and a failing `web-private` means private files are
  served (`docs/deploy.md`). Keep cron running: removals and reconciliation
  happen only in cron runs, and `doctor` reports cron as stopped after an
  hour without a run. Calls of the public cron address also refresh that
  heartbeat, so a missing cron job can go unnoticed (ADR 0014 §4a).
- After a clock jump stops removal, check the host's date before running
  `accept-clock` (ADR 0010 §9).
- After a device is lost or compromised, revoke it with the words (ADR 0008
  §6): `bakkit devices` tells its key by its enrollment and its versions
  and `bakkit revoke-device` revokes it; the window does not offer this yet.
  When it is not known which device it was, a closure taken back revokes
  them all (`docs/deploy.md`). Assume that whoever has it can read
  everything backed up before and after. If that matters, export, have the
  administrator reset the claim and start over with new words (section 3.5).
- Where the deletion delay helps: a stolen device or session, a client's
  mistake, and an unwanted removal or closure ordered with the words,
  provided someone recalls or cancels it within the delay (ADR 0010 §1).
  Where it does not help: against the hosting administrator or a compromised
  server (plan §2.2); once the collector has begun, which answers `TOO_LATE`
  (ADR 0010 §3); when nobody looks within the delay (ADR 0010 §10); for held
  versions under a closure that runs its course (ADR 0010 §6); and for the
  old repository after a claim reset (ADR 0010 §7).

## 7. What this document does not cover

- The security of the hosting company's infrastructure, operating system,
  PHP, web server, TLS configuration and certificates.
- The security of the user's desktop: the operating system, the keyring and
  how it is unlocked, disk encryption, other programs in the session.
- The correctness of the cryptographic libraries, and side channels such as
  timing.
- Proof that the implementation matches the ADRs. Tests and coverage are not
  cryptographic assurance (plan §16).
- Availability after the loss of the host: there is no second copy (plan
  §2.2).
- Physical threats to the owner and coercion.
- Future repository formats and algorithm migration.

## Open questions

1. **Rollback detection.** Decided by the owner on 2026-12-07: a device
   compares the server's last commit number and newest event with its own
   record and reports a server that went back (section 5). What remains
   open is what plan §2.2 already says: a fresh client has no checkpoint,
   and a server that lies about how far its record goes is not caught.
2. **Commit signatures.** The server keeps each commit's signature and
   does not serve it (`crates/protocol/src/storage.rs`). The content and the
   reference digest do not need it (section 5), but without it a reader
   cannot check a tombstone, or which device made a version. Should version
   records carry the signature, with a way for a reader to check that its
   key was the owner's?
3. **Chunk lengths.** Plaintext chunk lengths are in the clear (ADR 0007
   §5) and the chunking has no key (`crates/core/src/chunking.rs`), so a
   known file of many chunks can be recognised (section 4); ADR 0007 §2 and
   ADR 0009 §1 state the limit. Whether to key the chunker or pad
   lengths is a decision for a later format.
4. **HTTPS for the page.** The shipped `.htaccess` and the nginx rules set
   no `Strict-Transport-Security` header and do not redirect `http` to
   `https`. Should they?
5. **Origin of the server ZIP.** It is unsigned, and its `SHA256SUMS` is an
   integrity check only (ADR 0014 §4a). Rebuilding from the tag is the
   available check. A build from a clone in another directory, under
   another umask, time zone and locale, gives the same bytes (ADR 0014 §2),
   and so does a build in a pinned Debian 13 container
   (`scripts/rebuild-in-container`, 2026-12-07); another computer has not
   been tried. Whether to sign the ZIP is open.
6. **Hosts without a command line.** Decided by the owner on 2026-12-07:
   the cron address carries out a command of `bin/admin.php` that the
   owner uploads as `admin-request`, once, and keeps the outcome in
   `admin-result` (ADR 0014 §4a). What remains open: plan §8.4 asks for
   documented administrative account lock and recovery procedures; beyond
   `reset-claim`, none exist (`docs/deploy.md`, "When an account is at
   risk").
7. **Key rotation and changing the words.** Plan §5 describes rewrapping on
   a change of the words and a separate rotation after a compromise. Neither
   is offered to the owner (no route in `server/src/App.php`); the core can
   rewrap (ADR 0007 §8, test C09), and ADR 0007 §8 says that no client
   offers it.
8. **A way back after a claim reset.** Plan §4.2 asks for an old-owner
   recovery path or an administrator's reversal during the quarantine;
   neither exists (ADR 0010 §15).
