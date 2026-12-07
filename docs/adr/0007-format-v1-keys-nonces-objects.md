# ADR 0007: Repository format v1: canonical encoding, keys, nonces, objects, envelope

Status: accepted (2026-12-03). Settles gate G5. Normative for `bakkit-core`.
The known-answer vectors under `fixtures/format-v1/`, computed by an
independent PHP implementation, belong to this decision.

Primitives come from maintained libraries only: AES-256-GCM (`aes-gcm`),
HKDF-SHA-256 (`hkdf`), HMAC-SHA-256 (`hmac`), SHA-256 (`sha2`), Argon2id
(`argon2`), BIP-39 word encoding (`bip39`). Nothing below defines a new
primitive; it defines how their inputs are built.

## 1. Canonical encoding

Every byte string that is authenticated, signed, hashed for an ID or stored as
structured plaintext uses one encoding, so that Rust, WASM and PHP produce the
same bytes without a general-purpose serializer.

A message is a domain tag followed by fields in the fixed order its definition
gives:

| Element | Encoding |
|---|---|
| domain tag | ASCII bytes of the tag, then one `0x00` byte |
| `u8` | 1 byte |
| `u32` | 4 bytes, big-endian |
| `u64` | 8 bytes, big-endian |
| `i64` | 8 bytes, big-endian two's complement |
| `fixed[n]` | exactly n bytes |
| `bytes` | `u32` length, then that many bytes |
| `string` | `bytes` holding UTF-8; compared byte for byte, never normalized |
| `list<T>` | `u32` count, then each element |

There are no optional fields, no field names and no alternative forms of a
value. A decoder rejects a wrong domain tag, a length or count above the bound
its definition states, invalid UTF-8 in a `string` and any trailing byte.
Bounds are checked before memory is allocated for the value.

## 2. Identifiers

| ID | Size | Source |
|---|---|---|
| `account_id` | 16 bytes | server, stable across alias renames |
| `repository_id` | 16 bytes | random, chosen by the claiming client; new after an admin reset |
| `epoch` | `u64` | server, increases on claim reset |
| chunk ID | 32 bytes | `HMAC-SHA-256(dedup_key, "bakkit/v1/chunk-id" 0x00 ‖ plaintext)` |
| manifest ID, chunk-list ID | 16 bytes | random |

The chunk ID is keyed with a client-only key, so the server cannot tell
from the IDs whether an account holds a known file, and two accounts never
share IDs. The chunks' lengths are visible (section 5) and the chunking has
no key (section 6), so a known file of many chunks can still be recognised
by them ([threat model](../threat-model.md), section 4).

## 3. Secrets in the recovery envelope

All four are 32 bytes from the operating system or browser CSPRNG:

| Secret | Use |
|---|---|
| `content_master` | input key of every object key derivation |
| `dedup_key` | chunk IDs |
| `read_auth_seed` | Ed25519 seed of the browser read credential |
| `management_auth_seed` | Ed25519 seed of the recovery-management credential |

Device signing keys are separate, generated per device and never in the
envelope (delegation is ADR for gate G6).

## 4. Object keys and nonces

Object types: `1` chunk, `2` file manifest, `3` chunk list.

For an object of type `T` with ID `I` in repository `R`:

```
key        = HKDF-SHA-256(ikm = content_master, salt = R,
                          info = "bakkit/v1/object-key" 0x00 ‖ u8(T) ‖ bytes(I))        → 32 bytes
nonce_key  = HKDF-SHA-256(ikm = content_master, salt = R,
                          info = "bakkit/v1/object-nonce-key" 0x00 ‖ u8(T) ‖ bytes(I))  → 32 bytes
nonce      = first 12 bytes of HMAC-SHA-256(nonce_key, bytes(aad) ‖ bytes(input))
ciphertext = AES-256-GCM(key, nonce, aad, input)            with the full 16-byte tag
```

`input` is the exact byte string given to AES-GCM, that is the plaintext after
optional compression.

Why this shape:

- **One key per object ID.** No long-lived key sees a stream of nonces, so
  there is no global nonce counter to coordinate between devices and no
  random-nonce birthday bound on a shared key.
- **The nonce is a function of what is encrypted.** The same key and nonce
  can only meet again with the same AAD and input, which yields the same
  ciphertext: a crash retry, a second device uploading the same chunk and a
  repair all reproduce the object bit for bit. A different input under the
  same object ID (for example a chunk compressed by a different encoder
  version) gets a different nonce.
- **Separate nonce key.** The nonce is public; deriving it under its own key
  keeps it from revealing anything about equal inputs across objects.

Per-key limits, checked by the model test for C11:

| Limit | Value | Reason |
|---|---|---|
| input per encryption | at most 16 MiB (`aead::MAX_INPUT`) | far below the GCM limit of 2^36 − 32 bytes per nonce |
| distinct inputs under one object key | at most 2^20 by design, in practice a handful | a 96-bit PRF output collides with probability below 2^-57 at 2^20 inputs |
| objects per `content_master` | unbounded | HKDF outputs are independent per `info` |

Implementations must not encrypt with a caller-supplied nonce; the only
encryption entry point derives it as above.

## 5. Object blob

What the client uploads and the server stores, opaque to the server:

```
magic        fixed[4]  "BKO1"
type         u8
compression  u8        0 none, 1 raw DEFLATE
plain_len    u32       length after decompression
nonce        fixed[12]
body         input encrypted, followed by the 16-byte tag
```

Associated data, never stored, rebuilt by the reader from what it expects:

```
"bakkit/v1/object-aad" 0x00
u32 format (1) ‖ fixed[16] account_id ‖ fixed[16] repository_id ‖ u8 type ‖ bytes object_id
‖ u8 compression ‖ u32 plain_len ‖ u32 input_len
```

Reading an object, in this order, stopping at the first failure:

1. Length within the bound for its type; magic, type and compression known;
   `plain_len` within the bound for its type; the input length equal to
   `plain_len` without compression and shorter than `plain_len` with it.
2. AES-GCM decryption with the AAD built from the expected account,
   repository, type and ID.
3. Decompression into a buffer capped at `plain_len`; the result must be
   exactly `plain_len` bytes.
4. For a chunk: the recomputed chunk ID equals the expected ID.

No plaintext leaves the function unless all four steps passed.

Bounds: chunk plaintext at most 4 MiB; manifest and chunk-list plaintext at
most 8 MiB; compressed input shorter than `plain_len` (compression is used
only when it makes the input smaller, otherwise the object is stored with
compression 0).

## 6. Chunking and compression

Content-defined chunking with FastCDC (2020 variant): minimum 256 KiB,
average 1 MiB, maximum 4 MiB. These numbers are properties of format v1.
A file shorter than the minimum is one chunk; an empty file has no chunks.

Compression is raw DEFLATE from `miniz_oxide`, pure Rust so that native and
WASM run the same decoder. zstd was not chosen because its reference
implementation is C and would need a separate toolchain for the browser
build. The compression byte leaves room for another codec in a later format.

## 7. File manifest and chunk list

A file version is described by one manifest. Its plaintext:

```
"bakkit/v1/file-manifest" 0x00
fixed[16] root_id ‖ fixed[16] file_id ‖ u8 kind (1 file, 2 symlink)
‖ string relative_path (1 to 4096 bytes, '/' separated)
‖ u32 mode ‖ i64 mtime_ns ‖ u64 size ‖ fixed[32] content_sha256
‖ bytes symlink_target (empty unless kind is 2, at most 4096 bytes)
‖ u8 layout (0 inline, 1 chunk lists)
‖ layout 0: list<chunk_ref>        (at most 4096)
  layout 1: list<chunk_list_ref>   (at most 65536)

chunk_ref       = fixed[32] chunk_id ‖ u32 plain_len
chunk_list_ref  = fixed[16] chunk_list_id ‖ u32 chunk_count ‖ u64 plain_bytes
```

A chunk list's plaintext is
`"bakkit/v1/chunk-list" 0x00 ‖ list<chunk_ref>` with 1 to 65536 entries.

Rules a writer follows and a reader enforces, each a reason to reject:

- A `chunk_ref` has `plain_len` from 1 to 4 MiB. An empty file has no chunks.
- A `chunk_list_ref` has `chunk_count` from 1 to 65536 and `plain_bytes`
  between `chunk_count` and `chunk_count` times 4 MiB.
- `size` equals the sum of the `plain_len` (layout 0) or `plain_bytes`
  (layout 1) values.
- A symlink (kind 2) has a target of 1 to 4096 bytes without NUL, `size` 0,
  `content_sha256` of the empty string and no chunks. A file (kind 1) has an
  empty `symlink_target`.
- A writer uses layout 0 up to 4096 chunks and layout 1 above. A reader
  accepts either layout for any count within the bounds.

`relative_path` is UTF-8. A file name that is not valid UTF-8 cannot be
represented in format v1; what the agent does with one (skip and report) is
decided with the scanner in M3.

Restoring a file checks, besides every object: each chunk's length equals its
`plain_len`, each list's count and byte total equal its reference, the lengths
sum to `size`, and SHA-256 over the restored bytes equals `content_sha256`.
The restorer reports success only after the last check; the caller publishes
the temporary file only then.

Path rules are enforced when a manifest is built and again before restore: no
empty component, no `.` or `..`, no NUL, no leading `/`. Source deletion
(tombstones) and the root and tree catalog are defined with the commit
protocol in M3.

## 8. Recovery phrase and envelope

The recovery secret is 32 bytes of CSPRNG output shown as 24 words of the
BIP-39 English list (256 bits of entropy plus an 8-bit checksum). Only the
word encoding of BIP-39 is used: no PBKDF2 seed derivation, no passphrase.
Input is accepted as ASCII words separated by whitespace, case-insensitive;
anything else is rejected. The word list is pinned by SHA-256
`2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda`
(the 2048 words joined by newline, with a trailing newline).

Envelope bytes:

```
magic        fixed[4]  "BKE1"
kdf          u8        1 = Argon2id version 0x13
memory_kib   u32
iterations   u32
parallelism  u32
salt         fixed[16]
nonce        fixed[12]
body         fixed[144] the secrets message encrypted, with the 16-byte tag
```

```
kek        = Argon2id(password = the 32 entropy bytes, salt, memory_kib, iterations, parallelism) → 32 bytes
aad        = "bakkit/v1/envelope-aad" 0x00 ‖ u32 format (1) ‖ fixed[16] account_id ‖ fixed[16] repository_id
             ‖ u64 epoch ‖ u8 kdf ‖ u32 memory_kib ‖ u32 iterations ‖ u32 parallelism ‖ fixed[16] salt
plaintext  = fixed[32] content_master ‖ fixed[32] dedup_key ‖ fixed[32] read_auth_seed ‖ fixed[32] management_auth_seed
body       = AES-256-GCM(kek, nonce, aad, plaintext)
```

- Profile for new envelopes: 64 MiB, 3 iterations, parallelism 1.
- A reader accepts memory from 19 MiB to 256 MiB, iterations 1 to 10 and
  parallelism 1 to 4, and rejects everything else before running the KDF or
  allocating for it. The envelope has a fixed length; any other length is
  rejected first.
- Salt and nonce are fresh random values on every wrap, so a `kek` encrypts
  exactly one envelope.
- Argon2id stretches the cost of guessing; it adds no entropy. The security
  of the envelope is the 256 bits of the recovery secret.
- Changing the phrase would rewrap the same four secrets, and whoever holds
  a copy of an old envelope and the old phrase would still have them; the
  core does this and C09 tests it. No client offers the change yet, and one
  that does has to say so.

## 9. What a reader of a full server dump has

Object blobs, envelopes, the opaque reference graph and sizes. The four
secrets of section 3 exist only inside envelopes encrypted under a key derived
from the recovery secret, and every key of section 4 derives from
`content_master`.
Test C12 demonstrates this separation; it is not evidence about AES itself.
