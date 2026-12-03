<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Independent implementation of repository format v1, written from
 * docs/adr/0007-format-v1-keys-nonces-objects.md with PHP's own primitives
 * (OpenSSL AES-256-GCM, hash_hkdf, hash_hmac, libsodium Argon2id, zlib). It
 * shares no code with the Rust core, which is the point: when both agree on
 * the bytes, the ADR is unambiguous and neither side has a private quirk.
 *
 *   php reference.php vectors              print vectors.json
 *   php reference.php check FILE           open the objects the Rust core sealed
 *
 * Every key, ID and secret below is a public test value.
 */

if (PHP_SAPI !== 'cli') {
    http_response_code(404);
    exit;
}

const FORMAT = 1;
const TYPE_CHUNK = 1;
const TYPE_MANIFEST = 2;
const TYPE_CHUNK_LIST = 3;
const MAX_CHUNK_LEN = 4 * 1024 * 1024;
const MAX_METADATA_LEN = 8 * 1024 * 1024;

final class FormatError extends RuntimeException
{
}

function u8(int $value): string
{
    return chr($value);
}

function u32(int $value): string
{
    return pack('N', $value);
}

function u64(int $value): string
{
    return pack('J', $value);
}

function lengthPrefixed(string $bytes): string
{
    return u32(strlen($bytes)) . $bytes;
}

function domain(string $tag): string
{
    return $tag . "\0";
}

/** Reads the canonical encoding back, field by field. */
final class Reader
{
    private int $offset = 0;

    public function __construct(private readonly string $bytes, string $tag)
    {
        if (!str_starts_with($bytes, domain($tag))) {
            throw new FormatError('wrong domain tag');
        }
        $this->offset = strlen($tag) + 1;
    }

    public function fixed(int $length): string
    {
        if (strlen($this->bytes) - $this->offset < $length) {
            throw new FormatError('data ends early');
        }
        $this->offset += $length;
        return substr($this->bytes, $this->offset - $length, $length);
    }

    public function u8(): int
    {
        return ord($this->fixed(1));
    }

    public function u32(): int
    {
        return unpack('N', $this->fixed(4))[1];
    }

    public function u64(): int
    {
        return unpack('J', $this->fixed(8))[1];
    }

    public function bytes(int $limit): string
    {
        $length = $this->u32();
        if ($length > $limit) {
            throw new FormatError('length over its limit');
        }
        return $this->fixed($length);
    }

    public function finish(): void
    {
        if ($this->offset !== strlen($this->bytes)) {
            throw new FormatError('trailing bytes');
        }
    }
}

final class Repository
{
    public function __construct(
        private readonly string $accountId,
        private readonly string $repositoryId,
        private readonly string $contentMaster,
        private readonly string $dedupKey,
    ) {
    }

    public function chunkId(string $plaintext): string
    {
        return hash_hmac('sha256', domain('bakkit/v1/chunk-id') . $plaintext, $this->dedupKey, true);
    }

    /** @return array{key: string, nonce_key: string} */
    public function objectKeys(int $type, string $id): array
    {
        $derive = fn (string $tag): string => hash_hkdf(
            'sha256',
            $this->contentMaster,
            32,
            domain($tag) . u8($type) . lengthPrefixed($id),
            $this->repositoryId,
        );
        return ['key' => $derive('bakkit/v1/object-key'), 'nonce_key' => $derive('bakkit/v1/object-nonce-key')];
    }

    private function aad(int $type, string $id, int $compression, int $plainLength, int $inputLength): string
    {
        return domain('bakkit/v1/object-aad') . u32(FORMAT) . $this->accountId . $this->repositoryId
            . u8($type) . lengthPrefixed($id) . u8($compression) . u32($plainLength) . u32($inputLength);
    }

    /** @param bool|null $compress null: only when it makes the input smaller */
    public function seal(int $type, string $id, string $plaintext, ?bool $compress = null): string
    {
        $deflated = gzdeflate($plaintext, 9);
        $compress ??= strlen($deflated) < strlen($plaintext);
        if ($compress && strlen($deflated) >= strlen($plaintext)) {
            throw new FormatError('compression would not shrink this object');
        }
        $input = $compress ? $deflated : $plaintext;
        $compression = $compress ? 1 : 0;

        $aad = $this->aad($type, $id, $compression, strlen($plaintext), strlen($input));
        $keys = $this->objectKeys($type, $id);
        $nonce = substr(hash_hmac('sha256', lengthPrefixed($aad) . lengthPrefixed($input), $keys['nonce_key'], true), 0, 12);
        $tag = '';
        $ciphertext = openssl_encrypt($input, 'aes-256-gcm', $keys['key'], OPENSSL_RAW_DATA, $nonce, $tag, $aad, 16);
        if ($ciphertext === false) {
            throw new FormatError('encryption failed');
        }
        return 'BKO1' . u8($type) . u8($compression) . u32(strlen($plaintext)) . $nonce . $ciphertext . $tag;
    }

    public function open(int $type, string $id, string $blob): string
    {
        $limit = $type === TYPE_CHUNK ? MAX_CHUNK_LEN : MAX_METADATA_LEN;
        if (strlen($blob) < 22 + 16 || strlen($blob) > 22 + $limit + 16) {
            throw new FormatError('object length out of bounds');
        }
        if (substr($blob, 0, 4) !== 'BKO1' || ord($blob[4]) !== $type) {
            throw new FormatError('not the expected object');
        }
        $compression = ord($blob[5]);
        $plainLength = unpack('N', substr($blob, 6, 4))[1];
        $nonce = substr($blob, 10, 12);
        $ciphertext = substr($blob, 22, -16);
        $tag = substr($blob, -16);
        $inputLength = strlen($ciphertext);
        $fits = match ($compression) {
            0 => $inputLength === $plainLength,
            1 => $inputLength < $plainLength,
            default => throw new FormatError('unknown compression'),
        };
        if (!$fits || $plainLength > $limit) {
            throw new FormatError('lengths do not fit');
        }

        $aad = $this->aad($type, $id, $compression, $plainLength, $inputLength);
        $keys = $this->objectKeys($type, $id);
        $input = openssl_decrypt($ciphertext, 'aes-256-gcm', $keys['key'], OPENSSL_RAW_DATA, $nonce, $tag, $aad);
        if ($input === false) {
            throw new FormatError('object failed authentication');
        }
        $expectedNonce = substr(
            hash_hmac('sha256', lengthPrefixed($aad) . lengthPrefixed($input), $keys['nonce_key'], true),
            0,
            12,
        );
        if (!hash_equals($expectedNonce, $nonce)) {
            // Not a reader's duty, but a writer that derives nonces any other way is caught here.
            throw new FormatError('nonce is not the one derived from the input');
        }
        $plaintext = $compression === 1 ? @gzinflate($input, $plainLength) : $input;
        if ($plaintext === false || strlen($plaintext) !== $plainLength) {
            throw new FormatError('content does not match its declared length');
        }
        if ($type === TYPE_CHUNK && !hash_equals($this->chunkId($plaintext), $id)) {
            throw new FormatError('chunk content does not match its ID');
        }
        return $plaintext;
    }
}

/** @return array{0: string, 1: string} salt-independent key and the AAD */
function envelopeKeyAndAad(
    string $entropy,
    string $accountId,
    string $repositoryId,
    int $epoch,
    int $memoryKib,
    int $iterations,
    int $parallelism,
    string $salt,
): array {
    if ($parallelism !== 1) {
        throw new FormatError('libsodium derives with one lane only');
    }
    $key = sodium_crypto_pwhash(32, $entropy, $salt, $iterations, $memoryKib * 1024, SODIUM_CRYPTO_PWHASH_ALG_ARGON2ID13);
    $aad = domain('bakkit/v1/envelope-aad') . u32(FORMAT) . $accountId . $repositoryId . u64($epoch)
        . u8(1) . u32($memoryKib) . u32($iterations) . u32($parallelism) . $salt;
    return [$key, $aad];
}

function sealEnvelope(
    string $entropy,
    string $accountId,
    string $repositoryId,
    int $epoch,
    string $secrets,
    int $memoryKib,
    int $iterations,
    string $salt,
    string $nonce,
): string {
    [$key, $aad] = envelopeKeyAndAad($entropy, $accountId, $repositoryId, $epoch, $memoryKib, $iterations, 1, $salt);
    $tag = '';
    $ciphertext = openssl_encrypt($secrets, 'aes-256-gcm', $key, OPENSSL_RAW_DATA, $nonce, $tag, $aad, 16);
    return 'BKE1' . u8(1) . u32($memoryKib) . u32($iterations) . u32(1) . $salt . $nonce . $ciphertext . $tag;
}

function openEnvelope(string $entropy, string $accountId, string $repositoryId, int $epoch, string $envelope): string
{
    if (strlen($envelope) !== 189 || substr($envelope, 0, 4) !== 'BKE1' || ord($envelope[4]) !== 1) {
        throw new FormatError('not a format v1 envelope');
    }
    [, $memoryKib, $iterations, $parallelism] = unpack('N3', substr($envelope, 5, 12));
    if ($memoryKib < 19 * 1024 || $memoryKib > 256 * 1024 || $iterations < 1 || $iterations > 10) {
        throw new FormatError('KDF cost out of range');
    }
    $salt = substr($envelope, 17, 16);
    $nonce = substr($envelope, 33, 12);
    [$key, $aad] = envelopeKeyAndAad(
        $entropy,
        $accountId,
        $repositoryId,
        $epoch,
        $memoryKib,
        $iterations,
        $parallelism,
        $salt,
    );
    $secrets = openssl_decrypt(
        substr($envelope, 45, 128),
        'aes-256-gcm',
        $key,
        OPENSSL_RAW_DATA,
        $nonce,
        substr($envelope, -16),
        $aad,
    );
    if ($secrets === false) {
        throw new FormatError('envelope failed authentication');
    }
    return $secrets;
}

/** @param list<array{id: string, plain_len: int}> $chunks */
function encodeChunkRefs(array $chunks): string
{
    $encoded = u32(count($chunks));
    foreach ($chunks as $chunk) {
        $encoded .= $chunk['id'] . u32($chunk['plain_len']);
    }
    return $encoded;
}

/** @param array<string, mixed> $manifest */
function encodeManifest(array $manifest): string
{
    $encoded = domain('bakkit/v1/file-manifest') . $manifest['root_id'] . $manifest['file_id']
        . u8($manifest['kind']) . lengthPrefixed($manifest['relative_path']) . u32($manifest['mode'])
        . u64($manifest['mtime_ns']) . u64($manifest['size']) . $manifest['content_sha256']
        . lengthPrefixed($manifest['symlink_target']);
    if (isset($manifest['chunks'])) {
        return $encoded . u8(0) . encodeChunkRefs($manifest['chunks']);
    }
    $encoded .= u8(1) . u32(count($manifest['chunk_lists']));
    foreach ($manifest['chunk_lists'] as $list) {
        $encoded .= $list['id'] . u32($list['chunk_count']) . u64($list['plain_bytes']);
    }
    return $encoded;
}

/** @return list<array{id: string, plain_len: int}> */
function readChunkRefs(Reader $reader, int $limit): array
{
    $count = $reader->u32();
    if ($count > $limit) {
        throw new FormatError('too many chunk references');
    }
    $chunks = [];
    for ($index = 0; $index < $count; $index++) {
        $chunks[] = ['id' => $reader->fixed(32), 'plain_len' => $reader->u32()];
    }
    return $chunks;
}

/** @return array<string, mixed> */
function decodeManifest(string $bytes): array
{
    $reader = new Reader($bytes, 'bakkit/v1/file-manifest');
    $manifest = [
        'root_id' => $reader->fixed(16),
        'file_id' => $reader->fixed(16),
        'kind' => $reader->u8(),
        'relative_path' => $reader->bytes(4096),
        'mode' => $reader->u32(),
        'mtime_ns' => $reader->u64(),
        'size' => $reader->u64(),
        'content_sha256' => $reader->fixed(32),
        'symlink_target' => $reader->bytes(4096),
    ];
    $layout = $reader->u8();
    if ($layout === 0) {
        $manifest['chunks'] = readChunkRefs($reader, 4096);
    } elseif ($layout === 1) {
        $count = $reader->u32();
        if ($count > 65536) {
            throw new FormatError('too many chunk lists');
        }
        $manifest['chunk_lists'] = [];
        for ($index = 0; $index < $count; $index++) {
            $manifest['chunk_lists'][] = [
                'id' => $reader->fixed(16),
                'chunk_count' => $reader->u32(),
                'plain_bytes' => $reader->u64(),
            ];
        }
    } else {
        throw new FormatError('unknown chunk layout');
    }
    $reader->finish();
    return $manifest;
}

/** Restores a file from sealed objects, checking what format v1 says a restore checks. */
function restoreFile(Repository $repository, callable $fetch, string $manifestId): array
{
    $manifest = decodeManifest($repository->open(TYPE_MANIFEST, $manifestId, $fetch(TYPE_MANIFEST, $manifestId)));
    $content = hash_init('sha256');
    $size = 0;
    $appendChunks = function (array $chunks) use ($repository, $fetch, $content, &$size): int {
        $bytes = 0;
        foreach ($chunks as $chunk) {
            $plaintext = $repository->open(TYPE_CHUNK, $chunk['id'], $fetch(TYPE_CHUNK, $chunk['id']));
            if (strlen($plaintext) !== $chunk['plain_len']) {
                throw new FormatError('chunk length differs from its reference');
            }
            hash_update($content, $plaintext);
            $bytes += strlen($plaintext);
        }
        $size += $bytes;
        return $bytes;
    };
    if (isset($manifest['chunks'])) {
        $appendChunks($manifest['chunks']);
    } else {
        foreach ($manifest['chunk_lists'] as $list) {
            $listBytes = $repository->open(TYPE_CHUNK_LIST, $list['id'], $fetch(TYPE_CHUNK_LIST, $list['id']));
            $reader = new Reader($listBytes, 'bakkit/v1/chunk-list');
            $chunks = readChunkRefs($reader, 65536);
            $reader->finish();
            if (count($chunks) !== $list['chunk_count'] || $appendChunks($chunks) !== $list['plain_bytes']) {
                throw new FormatError('chunk list differs from its reference');
            }
        }
    }
    if ($size !== $manifest['size'] || !hash_equals(hash_final($content, true), $manifest['content_sha256'])) {
        throw new FormatError('restored content differs from its manifest');
    }
    return $manifest;
}

/** Bytes DEFLATE cannot shrink: a SHA-256 chain. */
function incompressible(string $seed, int $length): string
{
    $bytes = '';
    $block = hash('sha256', $seed, true);
    while (strlen($bytes) < $length) {
        $bytes .= $block;
        $block = hash('sha256', $block, true);
    }
    return substr($bytes, 0, $length);
}

function sequence(int $first, int $length): string
{
    return implode('', array_map(chr(...), range($first, $first + $length - 1)));
}

function vectors(): array
{
    $accountId = sequence(0x00, 16);
    $repositoryId = sequence(0x10, 16);
    $secrets = sequence(0x20, 128);
    $entropy = sequence(0xa0, 32);
    $epoch = 7;
    $repository = new Repository($accountId, $repositoryId, substr($secrets, 0, 32), substr($secrets, 32, 32));

    $envelopes = [];
    foreach ([[19 * 1024, 1], [64 * 1024, 3]] as $index => [$memoryKib, $iterations]) {
        $salt = sequence(0xc0 + $index, 16);
        $nonce = sequence(0xd0 + $index, 12);
        $envelopes[] = [
            'memory_kib' => $memoryKib,
            'iterations' => $iterations,
            'parallelism' => 1,
            'salt' => bin2hex($salt),
            'nonce' => bin2hex($nonce),
            'envelope' => bin2hex(sealEnvelope(
                $entropy,
                $accountId,
                $repositoryId,
                $epoch,
                $secrets,
                $memoryKib,
                $iterations,
                $salt,
                $nonce,
            )),
        ];
    }

    $derivations = [];
    foreach ([[TYPE_CHUNK, str_repeat("\x71", 32)], [TYPE_MANIFEST, str_repeat("\x72", 16)], [TYPE_CHUNK_LIST, str_repeat("\x72", 16)]] as [$type, $id]) {
        $keys = $repository->objectKeys($type, $id);
        $derivations[] = [
            'type' => $type,
            'id' => bin2hex($id),
            'key' => bin2hex($keys['key']),
            'nonce_key' => bin2hex($keys['nonce_key']),
        ];
    }

    $chunks = [];
    $chunkCases = [
        // name, plaintext, sealed with compression, whether the Rust encoder must produce the same bytes
        ['empty', '', false, true],
        ['one byte', 'B', false, true],
        ['incompressible', incompressible('chunk', 1500), false, true],
        ['text stored raw', str_repeat('bakkit ', 40), false, false],
        ['text compressed by zlib', str_repeat('bakkit ', 40), true, false],
        ['zeros compressed by zlib', str_repeat("\0", 3000), true, false],
    ];
    foreach ($chunkCases as [$name, $plaintext, $compress, $sameBytes]) {
        $id = $repository->chunkId($plaintext);
        $chunks[] = [
            'name' => $name,
            'plaintext' => bin2hex($plaintext),
            'chunk_id' => bin2hex($id),
            'blob' => bin2hex($repository->seal(TYPE_CHUNK, $id, $plaintext, $compress)),
            'rust_seals_the_same_bytes' => $sameBytes,
        ];
    }

    $files = [];
    $addFile = function (string $name, array $manifest, string $manifestId, array $pieces, ?int $perList) use (
        &$files,
        $repository,
    ): void {
        $objects = [];
        $refs = [];
        foreach ($pieces as $piece) {
            $id = $repository->chunkId($piece);
            $refs[] = ['id' => $id, 'plain_len' => strlen($piece)];
            $objects[] = ['type' => TYPE_CHUNK, 'id' => bin2hex($id), 'blob' => bin2hex($repository->seal(TYPE_CHUNK, $id, $piece))];
        }
        $content = implode('', $pieces);
        $manifest += ['size' => strlen($content), 'content_sha256' => hash('sha256', $content, true)];
        if ($perList === null) {
            $manifest['chunks'] = $refs;
        } else {
            $manifest['chunk_lists'] = [];
            foreach (array_chunk($refs, $perList) as $index => $listRefs) {
                $listId = str_repeat(chr(0xe0 + $index), 16);
                $listPlaintext = domain('bakkit/v1/chunk-list') . encodeChunkRefs($listRefs);
                $objects[] = [
                    'type' => TYPE_CHUNK_LIST,
                    'id' => bin2hex($listId),
                    'blob' => bin2hex($repository->seal(TYPE_CHUNK_LIST, $listId, $listPlaintext)),
                ];
                $manifest['chunk_lists'][] = [
                    'id' => $listId,
                    'chunk_count' => count($listRefs),
                    'plain_bytes' => array_sum(array_column($listRefs, 'plain_len')),
                ];
            }
        }
        $objects[] = [
            'type' => TYPE_MANIFEST,
            'id' => bin2hex($manifestId),
            'blob' => bin2hex($repository->seal(TYPE_MANIFEST, $manifestId, encodeManifest($manifest))),
        ];
        $files[] = [
            'name' => $name,
            'manifest_id' => bin2hex($manifestId),
            'root_id' => bin2hex($manifest['root_id']),
            'file_id' => bin2hex($manifest['file_id']),
            'kind' => $manifest['kind'],
            'relative_path' => $manifest['relative_path'],
            'mode' => $manifest['mode'],
            'mtime_ns' => $manifest['mtime_ns'],
            'symlink_target' => bin2hex($manifest['symlink_target']),
            'layout' => $perList === null ? 'inline' : 'chunk_lists',
            'chunk_lengths' => array_map(strlen(...), $pieces),
            'content' => bin2hex($content),
            'content_sha256' => bin2hex($manifest['content_sha256']),
            'objects' => $objects,
        ];
    };
    $entry = fn (int $fileByte, string $path, int $kind = 1, string $target = ''): array => [
        'root_id' => str_repeat("\x51", 16),
        'file_id' => str_repeat(chr($fileByte), 16),
        'kind' => $kind,
        'relative_path' => $path,
        'mode' => 0o100640,
        'mtime_ns' => 1_790_000_000_123_456_789,
        'symlink_target' => $target,
    ];
    $addFile('empty file', $entry(0x61, 'empty.txt'), str_repeat("\xf1", 16), [], null);
    $addFile(
        'two inline chunks',
        $entry(0x62, "docs/zpr\u{00e1}va 2026.txt"),
        str_repeat("\xf2", 16),
        ["first chunk of the report\n", incompressible('second', 900)],
        null,
    );
    $addFile(
        'five chunks in two chunk lists',
        $entry(0x63, 'big/archive.bin'),
        str_repeat("\xf3", 16),
        array_map(fn (int $index): string => incompressible("piece $index", 300 + $index), range(1, 5)),
        3,
    );
    $addFile('symlink', $entry(0x64, 'link', 2, '../docs/target'), str_repeat("\xf4", 16), [], null);
    $addFile(
        'file before 1970',
        ['mtime_ns' => -1_000_000_001] + $entry(0x65, 'old.txt'),
        str_repeat("\xf5", 16),
        ['x'],
        null,
    );

    return [
        'comment' => 'Format v1 known-answer vectors from fixtures/format-v1/reference.php. All values are public test data.',
        'format' => FORMAT,
        'account_id' => bin2hex($accountId),
        'repository_id' => bin2hex($repositoryId),
        'epoch' => $epoch,
        'recovery_entropy' => bin2hex($entropy),
        'secrets' => [
            'content_master' => bin2hex(substr($secrets, 0, 32)),
            'dedup_key' => bin2hex(substr($secrets, 32, 32)),
            'read_auth_seed' => bin2hex(substr($secrets, 64, 32)),
            'management_auth_seed' => bin2hex(substr($secrets, 96, 32)),
        ],
        'envelopes' => $envelopes,
        'object_keys' => $derivations,
        'chunks' => $chunks,
        'files' => $files,
    ];
}

/** Opens everything in a file the Rust core produced and compares it with what that file promises. */
function check(string $path): int
{
    $emitted = json_decode((string) file_get_contents($path), true, flags: JSON_THROW_ON_ERROR);
    $accountId = hex2bin($emitted['account_id']);
    $repositoryId = hex2bin($emitted['repository_id']);
    $secrets = openEnvelope(
        hex2bin($emitted['recovery_entropy']),
        $accountId,
        $repositoryId,
        $emitted['epoch'],
        hex2bin($emitted['envelope']),
    );
    $repository = new Repository($accountId, $repositoryId, substr($secrets, 0, 32), substr($secrets, 32, 32));

    $stored = [];
    $compressed = 0;
    foreach ($emitted['objects'] as $object) {
        $stored[$object['type'] . ':' . $object['id']] = hex2bin($object['blob']);
        $compressed += ord($stored[$object['type'] . ':' . $object['id']][5]);
    }
    $fetch = fn (int $type, string $id): string => $stored[$type . ':' . bin2hex($id)]
        ?? throw new FormatError('object is missing: ' . bin2hex($id));

    foreach ($emitted['files'] as $file) {
        $manifest = restoreFile($repository, $fetch, hex2bin($file['manifest_id']));
        $expected = [
            'relative_path' => $file['relative_path'],
            'kind' => $file['kind'],
            'mode' => $file['mode'],
            'mtime_ns' => $file['mtime_ns'],
            'size' => $file['size'],
            'content_sha256' => hex2bin($file['content_sha256']),
            'symlink_target' => hex2bin($file['symlink_target']),
        ];
        foreach ($expected as $field => $value) {
            if ($manifest[$field] !== $value) {
                throw new FormatError("{$file['relative_path']}: $field differs");
            }
        }
        // The content itself, rebuilt here from its description, not taken from the manifest.
        $content = match ($file['content']['kind']) {
            'literal' => hex2bin($file['content']['hex']),
            'zeros' => str_repeat("\0", $file['content']['length']),
        };
        if (hash('sha256', $content) !== $file['content_sha256'] || strlen($content) !== $file['size']) {
            throw new FormatError("{$file['relative_path']}: content differs from its description");
        }
        echo "ok {$file['relative_path']} ({$file['size']} bytes)\n";
    }
    if ($compressed === 0) {
        throw new FormatError('no compressed object in the file: the DEFLATE path was not exercised');
    }
    printf("%d files and %d objects (%d compressed) opened\n", count($emitted['files']), count($stored), $compressed);
    return 0;
}

try {
    switch ($argv[1] ?? '') {
        case 'vectors':
            echo json_encode(vectors(), JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_THROW_ON_ERROR), "\n";
            exit(0);
        case 'check':
            exit(check($argv[2] ?? throw new FormatError('check needs a file')));
        default:
            fwrite(STDERR, "usage: php reference.php vectors | check FILE\n");
            exit(2);
    }
} catch (FormatError | JsonException | SodiumException $error) {
    fwrite(STDERR, 'FAIL ' . $error->getMessage() . "\n");
    exit(1);
}
