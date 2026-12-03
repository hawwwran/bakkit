<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Account\Challenges;
use Bakkit\Server\Account\Sessions;
use Bakkit\Server\Auth\ChallengeBinding;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Http\Response;
use Bakkit\Server\Tests\Support\TestClient;

/** A03, A04 and the session half of A10. Signatures are real Ed25519 through Sodium. */
final class SessionTest extends AccountTestCase
{
    public function testASignedChallengeBecomesASessionOfItsScope(): void
    {
        $client = $this->claimed();
        $account = $this->lookup();
        foreach ([[Role::Device, Scope::Backup], [Role::Device, Scope::Read], [Role::Read, Scope::Read]] as [$role, $scope]) {
            $response = $this->openSession($client, $role, $scope);
            self::assertSame(201, $response->status);
            self::assertSame($scope->name(), $response->body['scope']);
            self::assertSame($this->clock->now()->getTimestamp() + Sessions::LIFETIME_SECONDS, $response->body['expires_at']);

            $session = $this->get("/api/v1/accounts/{$account['account_id']}/session", [], $response->body['token']);
            self::assertSame(200, $session->status);
            self::assertSame($role->label(), $session->body['role']);
            self::assertSame($scope->name(), $session->body['scope']);
            self::assertSame(bin2hex($client->keyId($role)), $session->body['key_id']);
        }
    }

    /** A03: a challenge is good for one session. */
    public function testAChallengeIssuesAtMostOneSession(): void
    {
        $client = $this->claimed();
        $challenge = $this->challenge($client, Role::Device, Scope::Backup);
        $body = [
            'challenge_id' => $challenge['challenge_id'],
            'signature' => bin2hex($client->sign(
                Role::Device,
                SignedMessage::session($this->binding($challenge, $client, Role::Device), Scope::Backup),
            )),
        ];
        $path = "/api/v1/accounts/{$challenge['account_id']}/sessions";

        self::assertSame(201, $this->post($path, $body)->status);
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post($path, $body));
        self::assertSame(1, $this->rowCount('sessions'));
    }

    /** A03: the statement that consumes a challenge lets one of two callers through. */
    public function testConsumingAChallengeSucceedsOnce(): void
    {
        $client = $this->claimed();
        $challenge = $this->challenge($client, Role::Device, Scope::Backup);
        $challenges = $this->services()->challenges;
        $accountId = (string) hex2bin($challenge['account_id']);
        $challengeId = (string) hex2bin($challenge['challenge_id']);

        self::assertNotNull($challenges->consume($accountId, $challengeId));
        self::assertNull($challenges->consume($accountId, $challengeId));
    }

    /**
     * A04: every field the signature covers. Each case signs correctly built
     * bytes for a binding that differs from the server's in one field.
     */
    public function testASignatureForAnotherBindingIsRejected(): void
    {
        $client = $this->claimed();
        $changes = [
            'audience' => ['serverId' => random_bytes(16)],
            'account' => ['accountId' => random_bytes(16)],
            'repository' => ['repositoryId' => random_bytes(16)],
            'epoch' => ['epoch' => 2],
            'key' => ['keyId' => $client->keyId(Role::Read)],
            'challenge' => ['challengeId' => random_bytes(16)],
            'nonce' => ['nonce' => random_bytes(32)],
            'expiry' => ['expiresAt' => $this->clock->now()->getTimestamp() + 3600],
        ];
        foreach ($changes as $what => $change) {
            $challenge = $this->challenge($client, Role::Device, Scope::Backup);
            $binding = new ChallengeBinding(...array_replace(
                get_object_vars($this->binding($challenge, $client, Role::Device)),
                $change,
            ));
            $response = $this->post("/api/v1/accounts/{$challenge['account_id']}/sessions", [
                'challenge_id' => $challenge['challenge_id'],
                'signature' => bin2hex($client->sign(Role::Device, SignedMessage::session($binding, Scope::Backup))),
            ]);
            self::assertError(401, 'AUTHENTICATION_FAILED', $response);
            self::assertSame(0, $this->rowCount('sessions'), $what);
        }
    }

    /** A04: wrong key, wrong scope, altered bytes, expired challenge. */
    public function testWrongKeyScopeBytesOrTimeAreRejected(): void
    {
        $client = $this->claimed();
        $attempt = function (\Closure $signature, int $waitSeconds = 0) use ($client): void {
            $challenge = $this->challenge($client, Role::Device, Scope::Read);
            $message = SignedMessage::session($this->binding($challenge, $client, Role::Device), Scope::Read);
            $this->clock->advanceSeconds($waitSeconds);
            $response = $this->post("/api/v1/accounts/{$challenge['account_id']}/sessions", [
                'challenge_id' => $challenge['challenge_id'],
                'signature' => bin2hex($signature($message, $challenge)),
            ]);
            self::assertError(401, 'AUTHENTICATION_FAILED', $response);
        };

        // Another key of the same client, and a stranger's device key.
        $attempt(fn (string $message): string => $client->sign(Role::Read, $message));
        $attempt(fn (string $message): string => (new TestClient())->sign(Role::Device, $message));
        // The challenge was issued for the read scope; a signature that asks for more does not fit it.
        $attempt(fn (string $message, array $challenge): string => $client->sign(
            Role::Device,
            SignedMessage::session($this->binding($challenge, $client, Role::Device), Scope::Backup),
        ));
        // Canonical bytes changed after signing would need another signature: one more byte, one flipped bit.
        $attempt(fn (string $message): string => $client->sign(Role::Device, $message . "\0"));
        $attempt(function (string $message) use ($client): string {
            $signature = $client->sign(Role::Device, $message);
            $signature[10] = chr(ord($signature[10]) ^ 1);
            return $signature;
        });
        // A correct signature that arrives after the challenge expired.
        $attempt(fn (string $message): string => $client->sign(Role::Device, $message), Challenges::LIFETIME_SECONDS);

        self::assertSame(0, $this->rowCount('sessions'));
    }

    /** A04: a challenge of one account does not open a session of another. */
    public function testAChallengeIsBoundToItsAccount(): void
    {
        $this->configure(['accounts' => [
            ['handle' => 'owner', 'alias' => ''],
            ['handle' => 'karel', 'alias' => 'karel'],
        ]]);
        $this->services()->sync->apply();
        $owner = $this->claimed();
        $karel = $this->claimed('karel');

        $challenge = $this->challenge($owner, Role::Device, Scope::Read);
        $signature = bin2hex($owner->sign(
            Role::Device,
            SignedMessage::session($this->binding($challenge, $owner, Role::Device), Scope::Read),
        ));
        $other = $this->lookup('karel')['account_id'];
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post("/api/v1/accounts/$other/sessions", [
            'challenge_id' => $challenge['challenge_id'],
            'signature' => $signature,
        ]));

        // And a token of one account is nothing at another.
        $token = $this->token($karel, Role::Device, Scope::Read, 'karel');
        self::assertSame(200, $this->get("/api/v1/accounts/$other/session", [], $token)->status);
        $ownerId = $this->lookup()['account_id'];
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->get("/api/v1/accounts/$ownerId/session", [], $token));
    }

    public function testATokenExpiresAndOnlyItsHashIsStored(): void
    {
        $client = $this->claimed();
        $account = $this->lookup()['account_id'];
        $token = $this->token($client, Role::Read, Scope::Read);

        $stored = $this->pdo->query('SELECT token_hash FROM sessions')->fetchColumn();
        self::assertSame(hash('sha256', (string) hex2bin($token), true), $stored);

        $this->clock->advanceSeconds(Sessions::LIFETIME_SECONDS - 1);
        self::assertSame(200, $this->get("/api/v1/accounts/$account/session", [], $token)->status);
        $this->clock->advanceSeconds(1);
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->get("/api/v1/accounts/$account/session", [], $token));
    }

    /**
     * Asking for a challenge needs no credential, so the bound must not be a
     * way to lock a key out: a further challenge replaces the oldest.
     */
    public function testAKeyHasABoundedNumberOfOpenChallengesAndCannotBeLockedOut(): void
    {
        $client = $this->claimed();
        $account = $this->lookup()['account_id'];
        $other = $this->challenge($client, Role::Read, Scope::Read);
        $issued = [];
        for ($count = 0; $count < Challenges::MAX_OPEN_PER_KEY + 3; $count++) {
            $issued[] = $this->challenge($client, Role::Device, Scope::Read);
            $this->clock->advanceSeconds(1);
        }
        $open = $this->pdo->prepare('SELECT COUNT(*) FROM challenges WHERE key_id = ? AND consumed_at IS NULL');
        $open->execute([$client->keyId(Role::Device)]);
        self::assertSame(Challenges::MAX_OPEN_PER_KEY, (int) $open->fetchColumn());

        $answer = fn (TestClient $client, Role $role, array $challenge): Response => $this->post(
            "/api/v1/accounts/$account/sessions",
            [
                'challenge_id' => $challenge['challenge_id'],
                'signature' => bin2hex($client->sign($role, SignedMessage::session(
                    $this->binding($challenge, $client, $role),
                    Scope::Read,
                ))),
            ],
        );
        self::assertError(401, 'AUTHENTICATION_FAILED', $answer($client, Role::Device, $issued[0]), 'the oldest was replaced');
        self::assertSame(201, $answer($client, Role::Device, end($issued))->status, 'the newest works');
        self::assertSame(201, $answer($client, Role::Read, $other)->status, 'another key is not affected');
    }
}
