# Format v1 fixtures

Known-answer data for the repository format of
[ADR 0007](../../docs/adr/0007-format-v1-keys-nonces-objects.md). Every key,
ID and secret in here is public test data.

| File | Made by | Checked by |
|---|---|---|
| `reference.php` | hand, from the ADR | n/a: it is the second implementation |
| `vectors.json` | `php reference.php vectors` | the Rust core, natively and in WebAssembly |
| `rust-objects.json` | the Rust core (`BAKKIT_WRITE_FIXTURES=1 cargo test -p bakkit-core --test format_fixtures`) | `php reference.php check rust-objects.json`, and the WebAssembly build, which must seal the same bytes |

`reference.php` uses PHP's OpenSSL, `hash_hkdf`, `hash_hmac`, libsodium
Argon2id and zlib and shares no code with the Rust core. Agreement between
the two is the evidence that the ADR can be implemented from its text.

A change to either JSON file is a change of the format or of an encoder
(DEFLATE output, chunk boundaries) and needs a reason in its commit.
`scripts/verify --milestone M1` regenerates `vectors.json` on the pinned PHP
image and fails when it differs from the committed file.
