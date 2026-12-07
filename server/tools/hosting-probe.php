<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * Bakkit hosting capability probe v2: PHP 8.x, one file, no dependencies.
 *
 * Upload it to the target host, open it once, keep the JSON, delete the file.
 * It uses only public RFC 8032 test vectors. It makes no network calls, runs
 * no shell commands, writes no files, reads no request parameters and needs
 * no database password.
 *
 * It answers the question a function_exists() check cannot: does Ed25519
 * verification on this host accept valid signatures and reject altered ones.
 * The vectors are repeated from src/Ed25519SelfTest.php because this file has
 * to work alone, before the server is installed.
 */
declare(strict_types=1);

if (PHP_SAPI !== 'cli') {
    header('Content-Type: application/json; charset=utf-8');
    header('Cache-Control: no-store');
    header('X-Content-Type-Options: nosniff');
}
ini_set('display_errors', '0');

const BAKKIT_PROBE_VECTORS = [
    [
        'd75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a',
        '',
        'e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155'
        . '5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b',
    ],
    [
        '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
        '72',
        '92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da'
        . '085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00',
    ],
    [
        'fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025',
        'af82',
        '6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac'
        . '18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a',
    ],
];

function bakkitProbeVerifies(string $signature, string $message, string $publicKey): bool
{
    try {
        return sodium_crypto_sign_verify_detached($signature, $message, $publicKey);
    } catch (Throwable) {
        return false;
    }
}

/** @return array{passed: bool, cases: list<array<string, bool>>} */
function bakkitProbeEd25519(): array
{
    $cases = [];
    $passed = true;
    foreach (BAKKIT_PROBE_VECTORS as [$publicKeyHex, $messageHex, $signatureHex]) {
        $publicKey = hex2bin($publicKeyHex);
        $message = hex2bin($messageHex);
        $signature = hex2bin($signatureHex);
        $alteredSignature = $signature;
        $alteredSignature[0] = chr(ord($alteredSignature[0]) ^ 1);
        $alteredKey = $publicKey;
        $alteredKey[0] = chr(ord($alteredKey[0]) ^ 1);
        $case = [
            'valid_accepted' => bakkitProbeVerifies($signature, $message, $publicKey),
            'altered_message_rejected' => !bakkitProbeVerifies($signature, $message . "\x00", $publicKey),
            'altered_signature_rejected' => !bakkitProbeVerifies($alteredSignature, $message, $publicKey),
            'altered_key_rejected' => !bakkitProbeVerifies($signature, $message, $alteredKey),
        ];
        $passed = $passed && !in_array(false, $case, true);
        $cases[] = $case;
    }
    return ['passed' => $passed, 'cases' => $cases];
}

$report = [
    'probe' => 'Bakkit hosting probe v2',
    'php_version' => PHP_VERSION,
    'php_version_ok' => version_compare(PHP_VERSION, '8.5.0', '>='),
    'sapi' => PHP_SAPI,
    'int_size_bits' => PHP_INT_SIZE * 8,
    'sodium_extension' => extension_loaded('sodium'),
    'sodium_library_version' => defined('SODIUM_LIBRARY_VERSION') ? SODIUM_LIBRARY_VERSION : null,
    'ed25519' => null,
    'pdo_drivers' => class_exists('PDO') ? PDO::getAvailableDrivers() : [],
    // In memory: the probe writes no files.
    'sqlite_version' => class_exists('PDO') && in_array('sqlite', PDO::getAvailableDrivers(), true)
        ? (string) (new PDO('sqlite::memory:'))->query('SELECT sqlite_version()')->fetchColumn()
        : null,
    'sha256_available' => in_array('sha256', hash_algos(), true),
    'fsync_available' => function_exists('fsync'),
    'limits' => [
        'memory_limit' => ini_get('memory_limit'),
        'max_execution_time' => ini_get('max_execution_time'),
        'max_input_time' => ini_get('max_input_time'),
        'post_max_size' => ini_get('post_max_size'),
        'upload_max_filesize' => ini_get('upload_max_filesize'),
        'open_basedir_set' => ini_get('open_basedir') !== '' && ini_get('open_basedir') !== false,
        'disabled_functions' => array_values(array_filter(array_map('trim', explode(',', (string) ini_get('disable_functions'))))),
    ],
    'verdict' => 'FAIL',
];

if ($report['sodium_extension'] && function_exists('sodium_crypto_sign_verify_detached')) {
    $report['ed25519'] = bakkitProbeEd25519();
}

$problems = [];
if (!$report['php_version_ok']) {
    $problems[] = 'PHP 8.5 or newer is required';
}
if ($report['int_size_bits'] !== 64) {
    $problems[] = '64-bit PHP is required';
}
if ($report['ed25519'] === null) {
    $problems[] = 'Sodium Ed25519 verification is unavailable';
} elseif (!$report['ed25519']['passed']) {
    $problems[] = 'Ed25519 verification gave a wrong answer; see ed25519.cases';
}
if ($report['sqlite_version'] === null) {
    $problems[] = 'the pdo_sqlite driver is missing';
} elseif (version_compare($report['sqlite_version'], '3.37.0', '<')) {
    $problems[] = 'SQLite 3.37 or newer is required (STRICT tables)';
}
if (!$report['sha256_available'] || !$report['fsync_available']) {
    $problems[] = 'sha256 or fsync() is missing';
}
$report['problems'] = $problems;
$report['verdict'] = $problems === [] ? 'PASS' : 'FAIL';
$report['scope'] = 'Capability check only: not an audit, and not a test of the database file, storage permissions or cron. '
    . 'Those are checked by bin/doctor.php once the server is installed.';

echo json_encode($report, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_INVALID_UTF8_SUBSTITUTE), "\n";
