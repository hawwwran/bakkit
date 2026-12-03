<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Account\Services;
use Bakkit\Server\App;
use Bakkit\Server\Auth\ChallengeBinding;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Config;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;
use Bakkit\Server\ServerState;
use Bakkit\Server\Tests\Support\TestClient;
use Bakkit\Server\Tests\TestEnvironment;

/**
 * Base for the account acceptance tests (A01 to A14): a migrated database
 * with the configured accounts, requests through `App::handle` as the front
 * controller makes them, and a client that signs with real Ed25519 keys.
 */
abstract class AccountTestCase extends DatabaseTestCase
{
    protected const ADDRESS = '192.0.2.10';

    /**
     * The tests send more requests from one address within one (frozen)
     * minute than the default limits allow. The rate-limit test in
     * PublicSurfaceTest sets its own.
     */
    protected const ROOMY_LIMITS = ['rate_limits' => ['per_address_per_minute' => 10000, 'total_per_minute' => 10000]];

    protected function setUp(): void
    {
        parent::setUp();
        $this->configure([]);
        $this->migrator()->migrate();
        (new ServerState($this->pdo, $this->clock))->setOnce(ServerState::SERVER_ID, TestEnvironment::SERVER_ID);
        $this->services()->sync->apply();
    }

    /** @param array<string, mixed> $overrides */
    protected function configure(array $overrides): void
    {
        $this->config = TestEnvironment::config($this->storageDir, $overrides + self::ROOMY_LIMITS);
    }

    protected function services(?Config $config = null): Services
    {
        return new Services($this->pdo, $this->clock, $config ?? $this->config);
    }

    protected function serverId(): string
    {
        return $this->config->serverIdBytes();
    }

    /** @param array<string, string> $query */
    protected function get(string $path, array $query = [], ?string $token = null): Response
    {
        return $this->send(new Request('GET', $path, $query, '', self::bearer($token), self::ADDRESS));
    }

    /** @param array<string, mixed> $body */
    protected function post(string $path, array $body = [], ?string $token = null): Response
    {
        $json = json_encode($body, JSON_THROW_ON_ERROR);
        return $this->send(new Request('POST', $path, [], $json, self::bearer($token), self::ADDRESS));
    }

    protected function send(Request $request): Response
    {
        return (new App($this->config, $this->clock, self::serverDir()))->handle($request);
    }

    /**
     * The account behind an alias, as the public lookup describes it.
     *
     * @return array<string, mixed>
     */
    protected function lookup(string $alias = ''): array
    {
        $response = $this->get('/api/v1/accounts', ['alias' => $alias]);
        self::assertSame(200, $response->status, json_encode($response->body));
        return $response->body;
    }

    /** Claims the account for a new client and returns that client. */
    protected function claimed(string $alias = ''): TestClient
    {
        $client = new TestClient();
        $response = $this->claim($client, $alias);
        self::assertSame(201, $response->status, json_encode($response->body));
        return $client;
    }

    protected function claim(TestClient $client, string $alias = ''): Response
    {
        $account = $this->lookup($alias);
        return $this->post(
            "/api/v1/accounts/{$account['account_id']}/claim",
            $client->claimBody($this->serverId(), (string) hex2bin($account['account_id']), $account['epoch']),
        );
    }

    /**
     * Asks for a challenge. `$scope` null asks for an operation challenge.
     *
     * @return array<string, mixed> the response body
     */
    protected function challenge(TestClient $client, Role $role, ?Scope $scope, string $alias = ''): array
    {
        $response = $this->requestChallenge($client, $role, $scope, $alias);
        self::assertSame(201, $response->status, json_encode($response->body));
        return $response->body + ['account_id' => $this->lookup($alias)['account_id']];
    }

    protected function requestChallenge(TestClient $client, Role $role, ?Scope $scope, string $alias = ''): Response
    {
        $account = $this->lookup($alias);
        $body = ['key_id' => bin2hex($client->keyId($role))]
            + ($scope === null ? ['purpose' => 'operation'] : ['purpose' => 'session', 'scope' => $scope->name()]);
        return $this->post("/api/v1/accounts/{$account['account_id']}/challenges", $body);
    }

    /** @param array<string, mixed> $challenge a challenge response body with `account_id` */
    protected function binding(array $challenge, TestClient $client, Role $role): ChallengeBinding
    {
        return new ChallengeBinding(
            $this->serverId(),
            (string) hex2bin($challenge['account_id']),
            (string) hex2bin($challenge['repository_id']),
            $challenge['epoch'],
            $client->keyId($role),
            (string) hex2bin($challenge['challenge_id']),
            (string) hex2bin($challenge['nonce']),
            $challenge['expires_at'],
        );
    }

    /** Opens a session the way a client does and returns the raw response. */
    protected function openSession(TestClient $client, Role $role, Scope $scope, string $alias = ''): Response
    {
        $challenge = $this->challenge($client, $role, $scope, $alias);
        $message = SignedMessage::session($this->binding($challenge, $client, $role), $scope);
        return $this->post("/api/v1/accounts/{$challenge['account_id']}/sessions", [
            'challenge_id' => $challenge['challenge_id'],
            'signature' => bin2hex($client->sign($role, $message)),
        ]);
    }

    /** @return string the session token in hex */
    protected function token(TestClient $client, Role $role, Scope $scope, string $alias = ''): string
    {
        $response = $this->openSession($client, $role, $scope, $alias);
        self::assertSame(201, $response->status, json_encode($response->body));
        return $response->body['token'];
    }

    /**
     * Sends one management operation signed by `$role` (the management key
     * unless a test wants to see another one refused).
     *
     * @param string $target the operation's parameters after the generation, raw bytes
     * @param array<string, mixed> $body what the route takes besides the proof
     */
    protected function operate(
        TestClient $client,
        Operation $operation,
        string $route,
        string $target = '',
        array $body = [],
        string $alias = '',
        Role $role = Role::Management,
        ?int $generation = null,
    ): Response {
        $challenge = $this->challenge($client, $role, null, $alias);
        $generation ??= $challenge['generation'];
        $message = SignedMessage::operation(
            $this->binding($challenge, $client, $role),
            $operation,
            pack('J', $generation) . $target,
        );
        return $this->post("/api/v1/accounts/{$challenge['account_id']}/$route", $body + [
            'challenge_id' => $challenge['challenge_id'],
            'generation' => $generation,
            'signature' => bin2hex($client->sign($role, $message)),
        ]);
    }

    protected function enroll(TestClient $owner, TestClient $device, string $alias = ''): Response
    {
        $publicKey = $device->publicKey(Role::Device);
        return $this->operate(
            $owner,
            Operation::EnrollDevice,
            'devices',
            $publicKey,
            ['device_public_key' => bin2hex($publicKey)],
            $alias,
        );
    }

    protected function revoke(TestClient $owner, TestClient $device, string $alias = ''): Response
    {
        $keyId = $device->keyId(Role::Device);
        return $this->operate($owner, Operation::RevokeDevice, 'devices/' . bin2hex($keyId) . '/revoke', $keyId, [], $alias);
    }

    protected function scheduleClosure(TestClient $owner, ?int $days = null): Response
    {
        $days ??= $this->config->deletionProtectionDays;
        return $this->operate(
            $owner,
            Operation::ScheduleClosure,
            'closure/schedule',
            pack('N', $days),
            ['deletion_protection_days' => $days],
        );
    }

    protected function cancelClosure(TestClient $owner): Response
    {
        return $this->operate($owner, Operation::CancelClosure, 'closure/cancel');
    }

    protected function rowCount(string $table): int
    {
        return (int) $this->pdo->query("SELECT COUNT(*) FROM `$table`")->fetchColumn();
    }

    protected static function assertError(int $status, string $code, Response $response, string $message = ''): void
    {
        self::assertSame(
            [$status, ['error' => ['code' => $code]]],
            [$response->status, $response->body],
            $message,
        );
    }

    private static function bearer(?string $token): ?string
    {
        return $token === null ? null : 'Bearer ' . $token;
    }
}
