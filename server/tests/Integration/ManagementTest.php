<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Http\Access;
use Bakkit\Server\Http\Route;
use Bakkit\Server\Tests\Support\TestClient;

/** A05, A08, A12 and A13: what each credential may do, tried against the routes themselves. */
final class ManagementTest extends AccountTestCase
{
    /** A13: the recovery credentials alone bring a new device in and put the lost one out. */
    public function testTheManagementKeyEnrollsAReplacementAndRevokesTheLostDevice(): void
    {
        $lost = $this->claimed();
        $account = $this->lookup()['account_id'];
        $lostToken = $this->token($lost, Role::Device, Scope::Backup);

        // A fresh client holds what the recovery envelope gives it and its own new device key.
        $replacement = $lost->withNewDevice();
        $enrolled = $this->enroll($replacement, $replacement);
        self::assertSame(201, $enrolled->status, json_encode($enrolled->body));
        self::assertSame(bin2hex($replacement->keyId(Role::Device)), $enrolled->body['device_key_id']);
        $newToken = $this->token($replacement, Role::Device, Scope::Backup);

        $devices = $this->get("/api/v1/accounts/$account/devices", [], $this->token($replacement, Role::Read, Scope::Read));
        self::assertEqualsCanonicalizing(
            [bin2hex($lost->keyId(Role::Device)), bin2hex($replacement->keyId(Role::Device))],
            array_column($devices->body['devices'], 'key_id'),
        );
        self::assertSame(['active', 'active'], array_column($devices->body['devices'], 'state'));

        self::assertSame(200, $this->revoke($replacement, $lost)->status);

        // A08: the revoked device is out at once, with its token and its pending challenge.
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->get("/api/v1/accounts/$account/session", [], $lostToken));
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($lost, Role::Device, Scope::Read));
        self::assertSame(200, $this->get("/api/v1/accounts/$account/session", [], $newToken)->status);
        self::assertSame(201, $this->openSession($replacement, Role::Device, Scope::Backup)->status);
    }

    /** A08: a challenge the device asked for before its revocation is worthless afterwards. */
    public function testRevocationInvalidatesPendingChallenges(): void
    {
        $owner = $this->claimed();
        $second = $owner->withNewDevice();
        self::assertSame(201, $this->enroll($owner, $second)->status);

        $pending = $this->challenge($second, Role::Device, Scope::Backup);
        $signature = $second->sign(
            Role::Device,
            SignedMessage::session($this->binding($pending, $second, Role::Device), Scope::Backup),
        );
        self::assertSame(200, $this->revoke($owner, $second)->status);

        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post("/api/v1/accounts/{$pending['account_id']}/sessions", [
            'challenge_id' => $pending['challenge_id'],
            'signature' => bin2hex($signature),
        ]));
        self::assertSame(201, $this->openSession($owner, Role::Device, Scope::Backup)->status, 'the other device is unaffected');
        self::assertError(404, 'DEVICE_NOT_FOUND', $this->revoke($owner, $second));
        self::assertError(409, 'KEY_ALREADY_REGISTERED', $this->enroll($owner, $second));
    }

    /** A12: an authorization is good once, for the operation and target it names, on the state it names. */
    public function testAnOperationProofIsSingleUseAndBoundToOperationTargetAndGeneration(): void
    {
        $owner = $this->claimed();
        $account = $this->lookup()['account_id'];
        $device = $owner->withNewDevice();
        $publicKey = $device->publicKey(Role::Device);

        $challenge = $this->challenge($owner, Role::Management, null);
        $proof = fn (Operation $operation, string $target, ?int $generation = null): array => [
            'challenge_id' => $challenge['challenge_id'],
            'generation' => $generation ?? $challenge['generation'],
            'signature' => bin2hex($owner->sign(Role::Management, SignedMessage::operation(
                $this->binding($challenge, $owner, Role::Management),
                $operation,
                pack('J', $generation ?? $challenge['generation']) . $target,
            ))),
        ];
        $enrollment = $proof(Operation::EnrollDevice, $publicKey) + ['device_public_key' => bin2hex($publicKey)];

        self::assertSame(201, $this->post("/api/v1/accounts/$account/devices", $enrollment)->status);
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post("/api/v1/accounts/$account/devices", $enrollment), 'replay');

        $refused = [
            'signed for another key than the one sent' => function () use ($owner): void {
                $signedFor = (new TestClient())->publicKey(Role::Device);
                $sent = (new TestClient())->publicKey(Role::Device);
                $response = $this->operate($owner, Operation::EnrollDevice, 'devices', $signedFor, ['device_public_key' => bin2hex($sent)]);
                self::assertError(401, 'AUTHENTICATION_FAILED', $response);
            },
            'an enrollment proof at the closure route' => function () use ($owner): void {
                $days = $this->config->deletionProtectionDays;
                $response = $this->operate($owner, Operation::EnrollDevice, 'closure/schedule', pack('N', $days), ['deletion_protection_days' => $days]);
                self::assertError(401, 'AUTHENTICATION_FAILED', $response);
            },
            'a revocation proof for another device' => function () use ($owner, $device): void {
                $response = $this->operate(
                    $owner,
                    Operation::RevokeDevice,
                    'devices/' . bin2hex($owner->keyId(Role::Device)) . '/revoke',
                    $device->keyId(Role::Device),
                );
                self::assertError(401, 'AUTHENTICATION_FAILED', $response);
            },
            'a session challenge used as an operation proof' => function () use ($owner, $account): void {
                $session = $this->challenge($owner, Role::Read, Scope::Read);
                $response = $this->post("/api/v1/accounts/$account/closure/cancel", [
                    'challenge_id' => $session['challenge_id'],
                    'generation' => $session['generation'],
                    'signature' => bin2hex($owner->sign(Role::Read, 'anything')),
                ]);
                self::assertError(401, 'AUTHENTICATION_FAILED', $response);
            },
        ];
        $before = $this->accountState();
        foreach ($refused as $what => $attempt) {
            $attempt();
            self::assertSame($before, $this->accountState(), $what);
        }
    }

    /** A12: a decision made on an older state of the account is refused, with a signature that is otherwise valid. */
    public function testAStaleGenerationIsRefused(): void
    {
        $owner = $this->claimed();
        $generation = $this->challenge($owner, Role::Management, null)['generation'];
        self::assertSame(201, $this->enroll($owner, $owner->withNewDevice())->status);

        $third = $owner->withNewDevice()->publicKey(Role::Device);
        $response = $this->operate(
            $owner,
            Operation::EnrollDevice,
            'devices',
            $third,
            ['device_public_key' => bin2hex($third)],
            generation: $generation,
        );
        self::assertError(409, 'STALE_STATE', $response);
        self::assertSame(2, $this->rowCount('account_keys') - 2, 'two device keys, the third was not added');
    }

    /** A12: closure acknowledges the server's delay; it cannot choose one. */
    public function testClosureCannotCarryAPolicyOfItsOwn(): void
    {
        $owner = $this->claimed();
        foreach ([0, 1, $this->config->deletionProtectionDays - 1, $this->config->deletionProtectionDays + 1] as $days) {
            self::assertError(409, 'POLICY_MISMATCH', $this->scheduleClosure($owner, $days), "$days days");
        }
        self::assertSame('active', $this->lookup()['state']);
    }

    /**
     * A05 and A12: neither the read credential nor a device credential can
     * do what belongs to management, tried at every route that changes
     * something. The route table is walked, so a route added later is tried
     * too.
     */
    public function testReadAndDeviceCredentialsCannotChangeAnything(): void
    {
        $owner = $this->claimed();
        $account = $this->lookup()['account_id'];
        $before = $this->accountState();

        foreach ([Role::Read, Role::Device] as $role) {
            self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($owner, $role, null), 'no operation challenge');
        }
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($owner, Role::Read, Scope::Backup), 'no backup scope for the read key');
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($owner, Role::Management, Scope::Read), 'no session for the management key');

        $tokens = [
            'read' => $this->token($owner, Role::Read, Scope::Read),
            'device' => $this->token($owner, Role::Device, Scope::Backup),
        ];
        $changing = array_filter(
            $this->routes(),
            static fn (Route $route): bool => $route->method !== 'GET'
                && !str_ends_with($route->pattern, '/claim')
                && !str_ends_with($route->pattern, '/challenges')
                && !str_ends_with($route->pattern, '/sessions'),
        );
        // Uploading is what a device is for; everything else that changes
        // something is a management operation.
        $uploading = array_filter($changing, static fn (Route $route): bool => $route->access === Access::BackupSession);
        self::assertSame(
            ['plan', 'objects/{type}/{object_id}', 'commit', 'abort'],
            array_values(array_map(
                static fn (Route $route): string => substr($route->pattern, strlen('/api/v1/accounts/{account_id}/uploads/{upload_id}/')),
                $uploading,
            )),
        );
        foreach ($uploading as $route) {
            $path = strtr($route->pattern, [
                '{account_id}' => $account,
                '{upload_id}' => str_repeat('ab', 16),
                '{type}' => '1',
                '{object_id}' => str_repeat('cd', 32),
            ]);
            self::assertError(403, 'SCOPE_NOT_SUFFICIENT', $this->post($path, [], $tokens['read']), $route->pattern);
        }
        // A lease delays removal for a bounded time and changes nothing
        // else; whoever may read may take one.
        $leasing = array_filter($changing, static fn (Route $route): bool => str_contains($route->pattern, '/leases'));
        self::assertCount(3, $leasing, 'open, renew, release');
        foreach ($leasing as $route) {
            self::assertSame(Access::ReadSession, $route->access, $route->pattern);
        }
        $mutating = array_diff_key($changing, $uploading, $leasing);
        self::assertCount(7, $mutating, 'enroll, revoke, schedule and cancel closure, schedule removal, recall, release');

        foreach ($mutating as $route) {
            self::assertSame(Access::Signature, $route->access, $route->pattern);
            $path = strtr($route->pattern, [
                '{account_id}' => $account,
                '{key_id}' => bin2hex($owner->keyId(Role::Device)),
                '{version_id}' => str_repeat('ef', 16),
            ]);
            foreach ($tokens as $who => $token) {
                // A session token is not an authorization for an operation.
                $response = $this->post($path, ['deletion_protection_days' => 30], $token);
                self::assertSame(400, $response->status, "$who token at {$route->pattern}");

                // Neither is a signature by that key over a challenge it could get.
                $role = $who === 'read' ? Role::Read : Role::Device;
                $session = $this->challenge($owner, $role, Scope::Read);
                $response = $this->post($path, [
                    'challenge_id' => $session['challenge_id'],
                    'generation' => $session['generation'],
                    'signature' => bin2hex($owner->sign($role, SignedMessage::operation(
                        $this->binding($session, $owner, $role),
                        Operation::CancelClosure,
                        pack('J', $session['generation']),
                    ))),
                    'device_public_key' => bin2hex((new TestClient())->publicKey(Role::Device)),
                    'deletion_protection_days' => 30,
                ], $token);
                self::assertError(401, 'AUTHENTICATION_FAILED', $response, "$who key at {$route->pattern}");
            }
        }
        self::assertSame($before, $this->accountState());
    }

    /** A12: there is no route for policy, quota or purge, whoever asks. */
    public function testNoRouteChangesPolicyQuotaOrRemovesData(): void
    {
        $patterns = array_map(static fn (Route $route): string => $route->method . ' ' . $route->pattern, $this->routes());
        self::assertSame([
            'GET /api/v1/capabilities',
            'GET /api/v1/health',
            'GET /api/v1/accounts',
            'POST /api/v1/accounts/{account_id}/claim',
            'GET /api/v1/accounts/{account_id}/envelope',
            'POST /api/v1/accounts/{account_id}/challenges',
            'POST /api/v1/accounts/{account_id}/sessions',
            'GET /api/v1/accounts/{account_id}/session',
            'GET /api/v1/accounts/{account_id}/devices',
            'POST /api/v1/accounts/{account_id}/devices',
            'POST /api/v1/accounts/{account_id}/devices/{key_id}/revoke',
            'POST /api/v1/accounts/{account_id}/closure/schedule',
            'POST /api/v1/accounts/{account_id}/closure/cancel',
            'POST /api/v1/accounts/{account_id}/uploads/{upload_id}/plan',
            'POST /api/v1/accounts/{account_id}/uploads/{upload_id}/objects/{type}/{object_id}',
            'POST /api/v1/accounts/{account_id}/uploads/{upload_id}/commit',
            'POST /api/v1/accounts/{account_id}/uploads/{upload_id}/abort',
            'GET /api/v1/accounts/{account_id}/versions',
            'GET /api/v1/accounts/{account_id}/objects/{type}/{object_id}',
            'GET /api/v1/accounts/{account_id}/usage',
            'POST /api/v1/accounts/{account_id}/versions/{version_id}/removal',
            'POST /api/v1/accounts/{account_id}/versions/{version_id}/recall',
            'POST /api/v1/accounts/{account_id}/versions/{version_id}/release',
            'GET /api/v1/accounts/{account_id}/lifecycle',
            'GET /api/v1/accounts/{account_id}/events',
            'POST /api/v1/accounts/{account_id}/leases',
            'POST /api/v1/accounts/{account_id}/leases/{lease_id}/renew',
            'POST /api/v1/accounts/{account_id}/leases/{lease_id}/release',
        ], $patterns, 'a new route belongs in this list and in the tests that walk the table');
    }

    public function testTheNumberOfActiveDevicesIsBounded(): void
    {
        $owner = $this->claimed();
        for ($count = 1; $count < \Bakkit\Server\Account\Keys::MAX_ACTIVE_DEVICES; $count++) {
            self::assertSame(201, $this->enroll($owner, $owner->withNewDevice())->status);
        }
        self::assertError(409, 'TOO_MANY_DEVICES', $this->enroll($owner, $owner->withNewDevice()));
    }

    /** @return list<Route> */
    private function routes(): array
    {
        return (new \Bakkit\Server\App($this->config, $this->clock, self::serverDir()))->routes();
    }

    /** What an operation could change, for before-and-after comparisons. */
    private function accountState(): string
    {
        $account = $this->pdo->query('SELECT state, epoch, generation, repository_id FROM accounts')->fetchAll();
        $keys = $this->pdo->query('SELECT key_id, role, state FROM account_keys ORDER BY key_id')->fetchAll();
        return bin2hex(serialize([$account, $keys]));
    }
}
