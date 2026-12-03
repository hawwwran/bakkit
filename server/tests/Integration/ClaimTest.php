<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Tests\Support\TestClient;

/** A01, A02 and the claim half of A13. The 20-way race over HTTP is in the client tests. */
final class ClaimTest extends AccountTestCase
{
    /** A01: one of many claimants wins, the others get a conflict, and the winner's retry is the same answer. */
    public function testOneClaimWinsAndItsRetryReturnsTheSameRepository(): void
    {
        $clients = array_map(static fn (): TestClient => new TestClient(), range(1, 20));
        $statuses = array_map(fn (TestClient $client): int => $this->claim($client)->status, $clients);
        self::assertSame(array_merge([201], array_fill(0, 19, 409)), $statuses);

        $account = $this->lookup();
        self::assertSame('active', $account['state']);
        self::assertSame(bin2hex($clients[0]->repositoryId), $account['repository_id']);

        $retry = $this->claim($clients[0]);
        self::assertSame(200, $retry->status);
        self::assertSame($account['repository_id'], $retry->body['repository_id']);
        self::assertSame(bin2hex($clients[0]->keyId(Role::Device)), $retry->body['device_key_id']);

        self::assertError(409, 'ACCOUNT_ALREADY_CLAIMED', $this->claim($clients[1]));
        self::assertSame(1, $this->rowCount('repositories'), 'no partial state from the losers');
        self::assertSame(3, $this->rowCount('account_keys'));
    }

    /** A retry is the same request: the winner's idempotency ID with other content is a conflict. */
    public function testTheIdempotencyIdAloneDoesNotMakeARetry(): void
    {
        $winner = $this->claimed();
        $account = $this->lookup();
        $body = $winner->claimBody($this->serverId(), (string) hex2bin($account['account_id']), $account['epoch']);
        $other = (new TestClient())->claimBody($this->serverId(), (string) hex2bin($account['account_id']), $account['epoch']);
        $other['idempotency_id'] = $body['idempotency_id'];

        $response = $this->post("/api/v1/accounts/{$account['account_id']}/claim", $other);
        self::assertContains($response->status, [401, 409], 'the signatures no longer cover the request, or it conflicts');
        self::assertSame(bin2hex($winner->repositoryId), $this->lookup()['repository_id']);
    }

    /** A02: an unknown alias or account ID creates nothing. */
    public function testAnUnknownAliasOrAccountCreatesNothing(): void
    {
        self::assertError(404, 'ACCOUNT_NOT_FOUND', $this->get('/api/v1/accounts', ['alias' => 'nobody']));

        $client = new TestClient();
        $unknown = random_bytes(16);
        $response = $this->post(
            '/api/v1/accounts/' . bin2hex($unknown) . '/claim',
            $client->claimBody($this->serverId(), $unknown, 1),
        );
        self::assertError(404, 'ACCOUNT_NOT_FOUND', $response);
        self::assertSame(1, $this->rowCount('accounts'));
        self::assertSame(0, $this->rowCount('repositories'));
        self::assertSame(0, $this->rowCount('account_keys'));
        self::assertSame([], glob($this->storageDir . '/*'), 'no storage was created');
    }

    public function testAClaimWithoutProofOfEveryKeyIsRefusedAndLeavesTheAccountUnclaimed(): void
    {
        $account = $this->lookup();
        $accountId = (string) hex2bin($account['account_id']);
        foreach (['management', 'read', 'device'] as $role) {
            $client = new TestClient();
            $body = $client->claimBody($this->serverId(), $accountId, 1);
            $body['signatures'][$role] = bin2hex((new TestClient())->sign(Role::Device, 'something else'));
            self::assertError(401, 'AUTHENTICATION_FAILED', $this->post("/api/v1/accounts/{$account['account_id']}/claim", $body));
        }
        // Signed for another server: the audience is part of the bytes.
        $body = (new TestClient())->claimBody(random_bytes(16), $accountId, 1);
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post("/api/v1/accounts/{$account['account_id']}/claim", $body));
        // A changed envelope after signing.
        $body = (new TestClient())->claimBody($this->serverId(), $accountId, 1);
        $body['envelope'] = substr($body['envelope'], 0, -2) . (str_ends_with($body['envelope'], '00') ? '01' : '00');
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post("/api/v1/accounts/{$account['account_id']}/claim", $body));

        self::assertSame('unclaimed', $this->lookup()['state']);
        self::assertSame(0, $this->rowCount('repositories'));
    }

    public function testAnEnvelopeNoClientWouldAcceptIsRefused(): void
    {
        $account = $this->lookup();
        $accountId = (string) hex2bin($account['account_id']);
        $path = "/api/v1/accounts/{$account['account_id']}/claim";
        $valid = (new TestClient())->claimBody($this->serverId(), $accountId, 1);

        $bad = [
            'short' => substr($valid['envelope'], 2),
            'long' => $valid['envelope'] . '00',
            'magic' => bin2hex('BKE2') . substr($valid['envelope'], 8),
            'kdf' => substr_replace($valid['envelope'], '02', 8, 2),
            'memory of 1 TiB' => substr_replace($valid['envelope'], '40000000', 10, 8),
            'no iterations' => substr_replace($valid['envelope'], '00000000', 18, 8),
            'uppercase hex' => strtoupper($valid['envelope']),
        ];
        foreach ($bad as $what => $envelope) {
            self::assertError(400, 'INVALID_REQUEST', $this->post($path, ['envelope' => $envelope] + $valid), $what);
        }
        self::assertSame('unclaimed', $this->lookup()['state']);
    }

    public function testAnAccountTheConfigurationClosesToClaimsCannotBeClaimed(): void
    {
        $this->configure(['accounts' => [['handle' => 'owner', 'alias' => '', 'claimable' => false]]]);
        self::assertError(403, 'CLAIM_NOT_PERMITTED', $this->claim(new TestClient()));
        self::assertSame('unclaimed', $this->lookup()['state']);
    }

    /** A13: recovery words that are not this account's cannot take it over or start another. */
    public function testOtherKeysNeitherEnterAClaimedAccountNorCreateAnother(): void
    {
        $this->claimed();
        $stranger = new TestClient();

        self::assertError(409, 'ACCOUNT_ALREADY_CLAIMED', $this->claim($stranger));
        foreach (Role::cases() as $role) {
            $scope = $role === Role::Management ? null : Scope::Read;
            self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($stranger, $role, $scope));
        }
        self::assertSame(1, $this->rowCount('accounts'));
        self::assertSame(1, $this->rowCount('repositories'));
        self::assertSame(0, $this->rowCount('challenges'));
    }
}
