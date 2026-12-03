<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * One of several processes that work on the same account at the same
 * moment (D05, D15). Reads a job as JSON on stdin, waits for the agreed
 * start time and prints what it did as JSON.
 *
 * `collect` is cron's removal: the reconciler and the collector, in small
 * batches. `recall` is an owner recalling versions one after another, each
 * with its own challenge and signature, through the same routes a client
 * uses.
 */

use Bakkit\Server\Account\Services;
use Bakkit\Server\App;
use Bakkit\Server\Auth\ChallengeBinding;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Database;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Storage\Services as StorageServices;
use Bakkit\Server\Tests\FixedClock;
use Bakkit\Server\Tests\Support\TestClient;
use Bakkit\Server\Tests\TestEnvironment;

require dirname(__DIR__) . '/bootstrap.php';

$job = json_decode((string) stream_get_contents(STDIN), true, 8, JSON_THROW_ON_ERROR);
$config = TestEnvironment::config($job['storage_dir'], $job['config']);
$clock = new FixedClock($job['now']);

if ($job['task'] === 'collect') {
    $pdo = Database::connect($config);
    $storage = new StorageServices($pdo, $clock, $config, new Services($pdo, $clock, $config));
    time_sleep_until($job['start_at']);
    $done = [];
    for ($round = 0; $round < $job['rounds']; $round++) {
        foreach ($storage->reconciler->run() + $storage->collector->run($job['batch']) as $what => $count) {
            $done[$what] = ($done[$what] ?? 0) + $count;
        }
    }
    echo json_encode($done, JSON_THROW_ON_ERROR), "\n";
    exit(0);
}

$owner = unserialize((string) base64_decode($job['client'], true), ['allowed_classes' => [TestClient::class]]);
$account = $job['account_id'];
$post = static function (string $path, array $body) use ($config, $clock, $account) {
    $request = new Request('POST', "/api/v1/accounts/$account/$path", [], json_encode($body, JSON_THROW_ON_ERROR), null, '192.0.2.10');
    return (new App($config, $clock, dirname(__DIR__, 2)))->handle($request);
};
time_sleep_until($job['start_at']);
$answers = [];
foreach ($job['version_ids'] as $versionId) {
    $challenge = $post('challenges', ['key_id' => bin2hex($owner->keyId(Role::Management)), 'purpose' => 'operation'])->body;
    $binding = new ChallengeBinding(
        $config->serverIdBytes(),
        (string) hex2bin($account),
        (string) hex2bin($challenge['repository_id']),
        $challenge['epoch'],
        $owner->keyId(Role::Management),
        (string) hex2bin($challenge['challenge_id']),
        (string) hex2bin($challenge['nonce']),
        $challenge['expires_at'],
    );
    $message = SignedMessage::operation($binding, Operation::RecallVersion, pack('J', $challenge['generation']) . hex2bin($versionId));
    $answer = $post("versions/$versionId/recall", [
        'challenge_id' => $challenge['challenge_id'],
        'generation' => $challenge['generation'],
        'signature' => bin2hex($owner->sign(Role::Management, $message)),
    ]);
    $answers[$versionId] = $answer->status === 200 ? $answer->body['state'] : $answer->body['error']['code'];
}
echo json_encode($answers, JSON_THROW_ON_ERROR), "\n";
