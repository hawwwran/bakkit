<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\App;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Http\Access;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Route;
use Bakkit\Server\RateLimiter;
use Bakkit\Server\Tests\Support\TestClient;

/** A10: what works without a credential is a short, bounded list. */
final class PublicSurfaceTest extends AccountTestCase
{
    public function testOnlyTheListedRoutesWorkWithoutACredential(): void
    {
        $routes = (new App($this->config, $this->clock, self::serverDir()))->routes();
        $open = array_values(array_filter(
            $routes,
            static fn (Route $route): bool => $route->access === Access::PublicStatic || $route->access === Access::PublicLimited,
        ));
        self::assertSame(
            [
                '/api/v1/capabilities',
                '/api/v1/health',
                '/api/v1/accounts',
                '/api/v1/accounts/{account_id}/envelope',
                '/api/v1/accounts/{account_id}/challenges',
            ],
            array_map(static fn (Route $route): string => $route->pattern, $open),
        );

        // Everything else that can be read, and every upload route, needs a session token.
        $client = $this->claimed();
        $account = $this->lookup()['account_id'];
        $withSession = array_filter(
            $routes,
            static fn (Route $route): bool => $route->access === Access::ReadSession || $route->access === Access::BackupSession,
        );
        self::assertCount(14, $withSession);
        foreach ($withSession as $route) {
            $path = strtr($route->pattern, [
                '{account_id}' => $account,
                '{upload_id}' => str_repeat('ab', 16),
                '{type}' => '1',
                '{object_id}' => str_repeat('cd', 32),
                '{lease_id}' => str_repeat('ef', 16),
            ]);
            foreach ([null, str_repeat('00', 32), 'not-hex', bin2hex($client->keyId(Role::Read))] as $token) {
                $response = $route->method === 'GET' ? $this->get($path, [], $token) : $this->post($path, [], $token);
                self::assertError(401, 'AUTHENTICATION_FAILED', $response, $route->pattern);
                self::assertSame('Bearer', $response->headers['WWW-Authenticate']);
            }
        }
    }

    public function testTheLookupSaysNoMoreThanIdentityAndState(): void
    {
        $this->claimed();
        self::assertSame(['account_id', 'epoch', 'state', 'repository_id'], array_keys($this->lookup()));
        foreach ([[], ['alias' => 'UPPER'], ['alias' => str_repeat('a', 33)], ['alias' => "a\n"], ['alias' => '-a']] as $query) {
            self::assertError(400, 'INVALID_REQUEST', $this->get('/api/v1/accounts', $query));
        }
    }

    public function testAnOversizedOrMalformedBodyIsRefusedBeforeAnythingElse(): void
    {
        $account = $this->lookup()['account_id'];
        $path = "/api/v1/accounts/$account/challenges";
        $send = fn (?string $body): array => (function () use ($path, $body) {
            $response = $this->send(new Request('POST', $path, [], $body, null, self::ADDRESS));
            return [$response->status, $response->body['error']['code']];
        })();

        self::assertSame([413, 'REQUEST_TOO_LARGE'], $send(null), 'a body over the largest limit arrives as null');
        // Only a plan or a commit may be larger than 64 KiB.
        self::assertSame([413, 'REQUEST_TOO_LARGE'], $send('{"padding":"' . str_repeat('a', Request::MAX_BODY_BYTES) . '"}'));
        foreach (['', 'null', '[]', '[1]', '"text"', '{"key_id":', '{"a":{"b":{"c":{"d":1}}}}'] as $body) {
            self::assertSame([400, 'INVALID_REQUEST'], $send($body), $body);
        }
        self::assertSame([400, 'INVALID_REQUEST'], $send('{"key_id":"zz","purpose":"session","scope":"read"}'));
        self::assertSame([400, 'INVALID_REQUEST'], $send('{"key_id":"' . str_repeat('00', 16) . '","purpose":"other"}'));
        self::assertSame([400, 'INVALID_REQUEST'], $send('{"key_id":"' . str_repeat('00', 16) . '","purpose":"session","scope":"all"}'));
    }

    public function testRequestBodiesAreCappedAtTheSapiBoundary(): void
    {
        // A body beyond what any JSON route takes is not read into memory at all.
        $over = Request::fromGlobals(['REQUEST_METHOD' => 'POST', 'REQUEST_URI' => '/x', 'CONTENT_LENGTH' => (string) (Request::MAX_JSON_BYTES + 1)]);
        self::assertNull($over->body);
        self::assertSame(Request::MAX_JSON_BYTES + 1, $over->contentLength);
        $within = Request::fromGlobals(['REQUEST_METHOD' => 'POST', 'REQUEST_URI' => '/x', 'CONTENT_LENGTH' => '2']);
        self::assertSame('', $within->body, 'php://input is empty under the command line');
        self::assertNull(Request::fromGlobals(['REQUEST_METHOD' => 'GET', 'REQUEST_URI' => '/x'])->contentLength);
        self::assertNull(Request::fromGlobals(['REQUEST_METHOD' => 'POST', 'REQUEST_URI' => '/x', 'CONTENT_LENGTH' => '-1'])->contentLength);
    }

    public function testUnknownPathsAndMethodsAnswerWithoutTouchingAccounts(): void
    {
        $account = $this->lookup()['account_id'];
        self::assertError(404, 'NOT_FOUND', $this->get("/api/v1/accounts/$account"));
        self::assertError(404, 'NOT_FOUND', $this->get('/api/v1/accounts/' . strtoupper($account) . '/envelope'));
        self::assertError(404, 'NOT_FOUND', $this->get('/api/v1/accounts/00/envelope'));
        $wrongMethod = $this->get("/api/v1/accounts/$account/claim");
        self::assertError(405, 'METHOD_NOT_ALLOWED', $wrongMethod);
        self::assertSame('POST', $wrongMethod->headers['Allow']);
        $both = $this->send(new Request('PUT', "/api/v1/accounts/$account/devices", [], '', null, self::ADDRESS));
        self::assertSame('GET, POST', $both->headers['Allow']);
    }

    public function testRoutesThatWorkBeforeAuthenticationAreRateLimitedPerAddressAndInTotal(): void
    {
        $this->config = \Bakkit\Server\Tests\TestEnvironment::config(
            $this->storageDir,
            ['rate_limits' => ['per_address_per_minute' => 3, 'total_per_minute' => 5]],
        );
        $lookup = fn (string $address): int => $this->send(
            new Request('GET', '/api/v1/accounts', ['alias' => ''], '', null, $address),
        )->status;

        self::assertSame([200, 200, 200, 429, 429, 429, 429], array_map($lookup, array_fill(0, 7, '198.51.100.1')));
        // The refused requests of the first address used up nothing of what the others share.
        self::assertSame([200, 200], array_map($lookup, array_fill(0, 2, '198.51.100.2')), 'another address has its own budget');
        self::assertSame(429, $lookup('198.51.100.3'), 'all addresses together are bounded: five were admitted');

        $refused = $this->send(new Request('GET', '/api/v1/accounts', ['alias' => ''], '', null, '198.51.100.1'));
        self::assertError(429, 'RATE_LIMITED', $refused);
        self::assertSame((string) (60 - $this->clock->now()->getTimestamp() % 60), $refused->headers['Retry-After']);

        // Static routes do not count and are not refused; neither are requests with a session.
        self::assertSame(200, $this->send(new Request('GET', '/api/v1/capabilities', [], '', null, '198.51.100.1'))->status);

        $this->clock->advanceSeconds(60);
        self::assertSame(200, $lookup('198.51.100.1'), 'the next minute is a new window');

        self::assertStringNotContainsString(
            '198.51.100',
            serialize($this->pdo->query('SELECT * FROM rate_limits')->fetchAll()),
            'no client address is stored',
        );
        $this->clock->advanceSeconds(120);
        $limiter = new RateLimiter($this->pdo, $this->clock, 3, 5);
        self::assertGreaterThan(0, $limiter->deleteOld());
        self::assertSame(0, $this->rowCount('rate_limits'));
    }

    public function testCronRemovesWhatExpired(): void
    {
        $client = $this->claimed();
        $this->token($client, Role::Read, Scope::Read);
        $this->challenge($client, Role::Read, Scope::Read);
        $services = $this->services();

        self::assertSame(0, $services->challenges->deleteExpired() + $services->sessions->deleteExpired());
        $this->clock->advanceSeconds(3600);
        self::assertSame(2, $services->challenges->deleteExpired(), 'the used and the open challenge');
        self::assertSame(1, $services->sessions->deleteExpired());
    }

    public function testTheBearerHeaderIsParsedStrictly(): void
    {
        $with = static fn (?string $header): ?string => (new Request('GET', '/', [], '', $header))->bearerToken();
        self::assertSame("\x00\xff", $with('Bearer 00ff'));
        foreach ([null, '', 'Bearer', 'Bearer ', 'bearer 00ff', 'Bearer 00FF', 'Bearer 0', 'Bearer 00ff ', 'Basic 00ff', 'Bearer 00ff,00'] as $header) {
            self::assertNull($with($header), var_export($header, true));
        }
    }
}
