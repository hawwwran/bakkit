# ADR 0008: Accounts, keys, signed messages and roles

Status: accepted (2026-12-03). Settles gate G6. Normative for the server's
account and session routes, `bakkit-protocol` and the browser bindings.

Signatures are Ed25519 (RFC 8032, no prehash, no context) from maintained
libraries: `ed25519-dalek` on the client, `sodium_crypto_sign_verify_detached`
on the server. Every signed message uses the canonical encoding of
[ADR 0007](0007-format-v1-keys-nonces-objects.md), section 1: a domain tag,
then fields in a fixed order. JSON carries values to and from the server,
binary ones as lowercase hex; it is never what is signed.

## 1. Identities

| Name | Form | Who chooses it | Changes |
|---|---|---|---|
| handle | `[a-z0-9_]{1,32}` | administrator, in the configuration | never; it ties a configuration entry to its account row |
| alias | empty, or `[a-z0-9][a-z0-9-]{0,31}` | administrator | renamed freely; not part of any signed message |
| `account_id` | 16 random bytes | server, when the account row is created | never |
| `repository_id` | 16 random bytes | the claiming client | a claim reset retires it; the next claim brings a new one |
| `epoch` | `u64`, starts at 1 | server | plus one on every claim reset |
| `server_id` | 16 bytes (the hex part of `srv_...`) | administrator, once | never; it is the audience of every signature |

An alias is a public name, not a secret. Looking one up answers whether the
account exists and whether it is claimed.

Account states and what they allow:

| State | Claim | Device sessions, enrollment | Read sessions | Management operations |
|---|---|---|---|---|
| `unclaimed` | yes | n/a | n/a | n/a |
| `active` | no | yes | yes | yes |
| `closure_pending` | no | no | yes | cancel closure, revoke device |

Every change of state, of the set of keys or of the epoch raises the
account's `generation` (`u64`). Management operations name the generation
they were decided on.

With no `accounts` entry in the configuration the server has one account
with the handle `owner` and the empty alias. Account rows are created from
the configuration by cron, the installer and `bin/migrate.php`, never by
an API request. Once an account with another handle or alias exists, a
configuration without `accounts` is an error and the server does not
serve: it does not recreate an implicit owner.

An existing account that `accounts` does not list is blocked, from the
moment `config.php` is saved. Every route of it and the lookup of its alias
answer 404 `ACCOUNT_NOT_FOUND`. Its row, keys and data stay, its deadlines
run on, but retention passes it over and no removal of it begins; one that
had begun is finished. Its entry put back makes it work as before. Until
then nobody else gets its alias: cron and `bin/migrate.php` refuse such a
list as a whole and change nothing, because a new unclaimed account under
a known alias could be claimed by anyone. (Until 2026-12-22 one missing
entry stopped the whole server.)

## 2. Keys and roles

| Role | Number | Seed | Key lives |
|---|---|---|---|
| 1 device | one per device | random on the device | in the device's key store only |
| 2 read | one per repository | `read_auth_seed` from the envelope | wherever the envelope was opened |
| 3 management | one per repository | `management_auth_seed` from the envelope | wherever the envelope was opened |

```
key_id = first 16 bytes of SHA-256("bakkit/v1/key-id" 0x00 ‖ u8 role ‖ fixed[32] public_key)
```

The role is part of the key ID and is stored with the key, so a public key
registered for one role cannot be presented for another.

What each role may do, enforced by the server for every route:

| Capability | device | read | management |
|---|---|---|---|
| open a `backup` session (read and upload) | yes | no | no |
| open a `read` session (catalog, history, objects) | yes | yes | no |
| enroll or revoke a device | no | no | yes, per operation |
| schedule a version's removal, recall, hold release, schedule or cancel closure (ADR 0010) | no | no | yes, per operation |
| change policy or quota, purge | no | no | no |

Whoever holds the recovery words can open the envelope and so holds the read
and the management key. Keeping a browser session read-only limits what a
session token can do; it does not protect against someone who has the words.

## 3. First claim

Unauthenticated, rate limited, one request:

```
"bakkit/v1/claim" 0x00
fixed[16] server_id ‖ fixed[16] account_id ‖ u64 epoch ‖ fixed[16] repository_id
‖ fixed[16] idempotency_id ‖ fixed[32] management_public_key ‖ fixed[32] read_public_key
‖ fixed[32] device_public_key ‖ fixed[32] SHA-256(envelope)
```

The request carries the fields, the envelope and three signatures over these
bytes, one by each of the three keys: proof that the claimant holds them.

The server accepts the claim only when the account is unclaimed at this
epoch, the three signatures verify, the envelope has the format v1 length,
magic and KDF bounds, and `repository_id` was never used on this server. One
SQL statement moves the account from unclaimed to claimed
(`UPDATE ... WHERE state = 'unclaimed' AND epoch = ?`); the keys and the
envelope are inserted in the same transaction. Of concurrent claimants
exactly one changes the row.

A repeated request with the same `idempotency_id` and the same bytes returns
the result of the first. Any other claim of a claimed account is a conflict.

The client stores its secrets (device key, repository secrets) before it
sends the claim, so a lost response cannot leave it with a claimed account
and no keys.

## 4. Challenges

Every proof of key possession after the claim answers a server challenge:

| Field | Value |
|---|---|
| `challenge_id` | 16 random bytes |
| `nonce` | 32 random bytes |
| `expires_at` | server time plus 120 seconds, as `i64` Unix seconds |
| bound to | account, key ID and purpose (`session` with a scope, or `operation`) at issue time |

A challenge is consumed by one SQL statement
(`UPDATE ... SET consumed_at = ? WHERE challenge_id = ? AND consumed_at IS NULL`)
before the signature is checked, so concurrent uses yield at most one
success and a failed attempt burns the challenge. Expired and consumed rows
are removed by cron.

The request for a challenge names the key ID and the purpose. The answer
carries everything the client signs that it cannot know by itself: challenge
ID, nonce, expiry and, for an operation, the account's generation.

## 5. Sessions

```
"bakkit/v1/session" 0x00
fixed[16] server_id ‖ fixed[16] account_id ‖ fixed[16] repository_id ‖ u64 epoch
‖ fixed[16] key_id ‖ u8 scope ‖ fixed[16] challenge_id ‖ fixed[32] nonce ‖ i64 expires_at
```

Scopes: `1` backup, `2` read. The server builds these bytes from its own
state and the stored challenge; the client sends only the challenge ID and
the signature. A signature made for another server, account, repository,
epoch, key, scope or challenge therefore does not verify.

A session token is 32 random bytes, sent as `Authorization: Bearer` in
lowercase hex. The server stores its SHA-256, the key ID, the scope and an
expiry of 15 minutes. A token is valid only while its key is active, the account's
epoch is the one it was issued under and, for the backup scope, the account
accepts backups.

## 6. Management operations

Management has no session. Each operation is authorized on its own:

```
"bakkit/v1/operation" 0x00
fixed[16] server_id ‖ fixed[16] account_id ‖ fixed[16] repository_id ‖ u64 epoch
‖ fixed[16] key_id ‖ fixed[16] challenge_id ‖ fixed[32] nonce ‖ i64 expires_at
‖ u8 operation ‖ bytes parameters
```

| Operation | `parameters` |
|---|---|
| 1 enroll device | `u64 generation ‖ fixed[32] device_public_key` |
| 2 revoke device | `u64 generation ‖ fixed[16] device_key_id` |
| 3 schedule closure | `u64 generation ‖ u32 deletion_protection_days` |
| 4 cancel closure | `u64 generation` |

The server rejects an operation whose `generation` is not the account's
current one: the signer decided on a state that no longer exists. For
operation 3 `deletion_protection_days` must equal the server's policy; it is
the signer's acknowledgment of the delay, not a value to set. No operation
carries a policy value to set or asks for an immediate purge.

Scheduling closure revokes every device key and deletes every session of a
device key, whatever its scope, in the same transaction. Cancelling returns the account to `active`
and re-enables nothing: a device comes back only through a new enrollment.
In M2 closure is this state change alone; what happens to the data when the
delay ends, and the operations 5 to 7 on one version, are
[ADR 0010](0010-history-and-protected-deletion.md).

This is the delegation format: a device key is valid because the management
key signed its enrollment (or the claim that carried it). A new client with
the recovery words enrolls itself this way, without any old device.

Revoking a device deletes its session tokens and open challenges in the same
transaction. Other devices are not affected.

The command line offers the list of device keys, enrollment and revocation
(`bakkit devices`, `enroll`, `revoke-device`, M9). The desktop window
enrolls, at setup and with "Recover access", and does not revoke yet.

A device key serves one account. The state directory of the command line,
like the agent's (ADR 0011), names the server and the account it belongs
to, and a claim, an enrollment or a backup of another account with it is
refused: a key enrolled in two accounts would outlive its revocation in
either. A directory from before this rule takes the account that next
takes its key. `enroll` in such a directory goes ahead only when its key is
active in the account: one revoked there may still be another account's,
so a new device key needs another state directory.

## 7. Routes

| Route | Authentication |
|---|---|
| `GET /api/v1/accounts?alias=` | none; rate limited; returns `account_id`, `epoch`, state, `repository_id` |
| `POST /api/v1/accounts/{account_id}/claim` | signatures of section 3; rate limited |
| `GET /api/v1/accounts/{account_id}/envelope` | none; rate limited; the current repository's envelope only |
| `POST /api/v1/accounts/{account_id}/challenges` | none; rate limited; only for a key that may use what it asks for |
| `POST /api/v1/accounts/{account_id}/sessions` | signature of section 5; rate limited |
| `GET /api/v1/accounts/{account_id}/session` | bearer token of either scope; what the token stands for |
| `GET /api/v1/accounts/{account_id}/devices` | bearer token of either scope |
| `POST /api/v1/accounts/{account_id}/devices` | operation 1; rate limited |
| `POST /api/v1/accounts/{account_id}/devices/{key_id}/revoke` | operation 2; rate limited |
| `POST /api/v1/accounts/{account_id}/closure/schedule` | operation 3; rate limited |
| `POST /api/v1/accounts/{account_id}/closure/cancel` | operation 4; rate limited |

The API uses GET and POST only. Shared hosts and the proxies in front of
them are known to refuse other methods, and a server that cannot be reached
for a revocation is worse than a route that is not shaped like REST.

The envelope is public by design (ADR 0007, section 8) so that recovery does
not depend on a credential that is inside it.

## 8. Administrator operations

From `bin/admin.php`, or on a host without a shell from a request the owner
uploads for the cron address (ADR 0014, section 4a); no route performs them.

- **Rename**: the alias changes in the configuration; `bin/migrate.php`
  applies it. Nothing signed contains the alias.
- **Claim reset**: revokes all keys, deletes sessions and challenges, raises
  the epoch and returns the account to unclaimed. The retired repository row
  and its envelope stay in SQL, marked retired with the time; they are not
  served under the account any more. Its objects stay in quarantine for
  the deletion-protection delay and are purged then (ADR 0010, section 7).

## 9. Limits

| Limit | Value |
|---|---|
| request body | 64 KiB on every route of this ADR |
| unauthenticated requests | per client address: 60 per minute; all addresses together: 600 per minute; both set in the configuration |
| open challenges per key | 5; a further one replaces the oldest, so that asking for challenges cannot lock a key out |
| devices per repository | 32 active |
| session lifetime | 15 minutes |

Rate limiting is a fixed window counted in SQL. It bounds abuse of the
public routes; it is not what protects the envelope.
