<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * One of several processes that plan an object at the same moment, for the
 * reservation race test (Q02). Reads a job as JSON on stdin, waits for the
 * agreed start time and prints what the plan answered.
 */

use Bakkit\Server\Account\Services;
use Bakkit\Server\ApiError;
use Bakkit\Server\Database;
use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\PlannedObject;
use Bakkit\Server\Storage\Services as StorageServices;
use Bakkit\Server\Tests\FixedClock;
use Bakkit\Server\Tests\TestEnvironment;

require dirname(__DIR__) . '/bootstrap.php';

$job = json_decode((string) stream_get_contents(STDIN), true, 8, JSON_THROW_ON_ERROR);
$config = TestEnvironment::config($job['storage_dir'], $job['config']);
$clock = new FixedClock($job['now']);
$pdo = Database::connect($config);
$services = new Services($pdo, $clock, $config);
$storage = new StorageServices($pdo, $clock, $config, $services);
$session = $services->sessions->authenticate(hex2bin($job['account_id']), hex2bin($job['token']));
if ($session === null) {
    fwrite(STDERR, "the worker's session is not valid\n");
    exit(1);
}
$object = new PlannedObject(
    ObjectRef::of(ObjectRef::CHUNK, random_bytes(32)),
    $job['size'],
    random_bytes(32),
    [],
);

time_sleep_until($job['start_at']);
try {
    $storage->uploads->plan($session, random_bytes(16), [$object]);
    echo "reserved\n";
} catch (ApiError $refusal) {
    echo $refusal->errorCode, "\n";
}
