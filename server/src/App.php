<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

use Bakkit\Server\Account\Services;
use Bakkit\Server\Api\AccountApi;
use Bakkit\Server\Api\LifecycleApi;
use Bakkit\Server\Api\StorageApi;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Diagnostics\Diagnostics;
use Bakkit\Server\Http\Access;
use Bakkit\Server\Http\Input;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;
use Bakkit\Server\Http\Route;
use Bakkit\Server\Storage\Services as StorageServices;
use PDO;

/** Routes one request. Holds no state between requests. */
final class App
{
    public const API_VERSION = 1;
    public const REPOSITORY_FORMAT = 1;

    private ?PDO $pdo = null;
    private ?AccountApi $accountApi = null;
    private ?Services $services = null;
    private ?StorageApi $storageApi = null;
    private ?StorageServices $storage = null;
    private ?LifecycleApi $lifecycleApi = null;

    public function __construct(
        private readonly Config $config,
        private readonly Clock $clock,
        private readonly string $serverDir,
    ) {
    }

    /**
     * @throws ConfigError when configuration and database do not belong
     *         together; the caller answers 503 and serves nothing
     */
    public function handle(Request $request): Response
    {
        $allowed = [];
        foreach ($this->routes() as $route) {
            $path = $route->match($request->path);
            if ($path === null) {
                continue;
            }
            if ($route->method !== $request->method) {
                $allowed[] = $route->method;
                continue;
            }
            try {
                $this->admit($route->access, $request);
                if (isset($path['account_id'])) {
                    $this->refuseBlocked($path['account_id']);
                }
                return ($route->handler)($request, $path);
            } catch (ApiError $error) {
                return Response::error($error->status, $error->errorCode, $error->headers, $error->details);
            }
        }
        if ($allowed !== []) {
            return Response::error(405, 'METHOD_NOT_ALLOWED', ['Allow' => implode(', ', array_unique($allowed))]);
        }
        return Response::error(404, 'NOT_FOUND');
    }

    /**
     * Every route of the API with what it demands. GET and POST only: some
     * shared hosts do not pass other methods through.
     *
     * @return list<Route>
     */
    public function routes(): array
    {
        $account = '/api/v1/accounts/{account_id}';
        $api = $this->accountApi(...);
        $storage = $this->storageApi(...);
        $lifecycle = $this->lifecycleApi(...);
        $session = fn (Scope $scope, \Closure $handler): \Closure =>
            fn (Request $request, array $path): Response =>
                $handler($api()->authenticate($request, $path['account_id'], $scope), $request, $path);
        $upload = "$account/uploads/{upload_id}";

        return [
            new Route('GET', '/api/v1/capabilities', Access::PublicStatic, fn (): Response => $this->capabilities()),
            new Route('GET', '/api/v1/health', Access::PublicStatic, fn (): Response => $this->health()),
            new Route('GET', '/api/v1/accounts', Access::PublicLimited, fn (Request $r): Response => $api()->lookup($r)),
            new Route('POST', "$account/claim", Access::Signature, fn (Request $r, array $p): Response => $api()->claim($r, $p)),
            new Route('GET', "$account/envelope", Access::PublicLimited, fn (Request $r, array $p): Response => $api()->envelope($r, $p)),
            new Route('POST', "$account/challenges", Access::PublicLimited, fn (Request $r, array $p): Response => $api()->challenge($r, $p)),
            new Route('POST', "$account/sessions", Access::Signature, fn (Request $r, array $p): Response => $api()->openSession($r, $p)),
            new Route('GET', "$account/session", Access::ReadSession, $session(Scope::Read, fn ($s): Response => $api()->session($s))),
            new Route('GET', "$account/devices", Access::ReadSession, $session(Scope::Read, fn ($s): Response => $api()->devices($s))),
            new Route('POST', "$account/devices", Access::Signature, fn (Request $r, array $p): Response => $api()->enrollDevice($r, $p)),
            new Route('POST', "$account/devices/{key_id}/revoke", Access::Signature, fn (Request $r, array $p): Response => $api()->revokeDevice($r, $p)),
            new Route('POST', "$account/closure/schedule", Access::Signature, fn (Request $r, array $p): Response => $lifecycle()->scheduleClosure($r, $p)),
            new Route('POST', "$account/closure/cancel", Access::Signature, fn (Request $r, array $p): Response => $lifecycle()->cancelClosure($r, $p)),
            new Route('POST', "$upload/plan", Access::BackupSession, $session(Scope::Backup, fn ($s, $r, $p): Response => $storage()->plan($s, $r, $p))),
            new Route('POST', "$upload/objects/{type}/{object_id}", Access::BackupSession, $session(Scope::Backup, fn ($s, $r, $p): Response => $storage()->storeObject($s, $r, $p))),
            new Route('POST', "$upload/commit", Access::BackupSession, $session(Scope::Backup, fn ($s, $r, $p): Response => $storage()->commit($s, $r, $p))),
            new Route('POST', "$upload/abort", Access::BackupSession, $session(Scope::Backup, fn ($s, $r, $p): Response => $storage()->abort($s, $p))),
            new Route('GET', "$account/versions", Access::ReadSession, $session(Scope::Read, fn ($s, $r): Response => $storage()->versions($s, $r))),
            new Route('GET', "$account/objects/{type}/{object_id}", Access::ReadSession, $session(Scope::Read, fn ($s, $r, $p): Response => $storage()->object($s, $p))),
            new Route('GET', "$account/usage", Access::ReadSession, $session(Scope::Read, fn ($s): Response => $storage()->usage($s))),
            new Route('POST', "$account/versions/{version_id}/removal", Access::Signature, fn (Request $r, array $p): Response => $lifecycle()->scheduleRemoval($r, $p)),
            new Route('POST', "$account/versions/{version_id}/recall", Access::Signature, fn (Request $r, array $p): Response => $lifecycle()->recall($r, $p)),
            new Route('POST', "$account/versions/{version_id}/release", Access::Signature, fn (Request $r, array $p): Response => $lifecycle()->releaseHold($r, $p)),
            new Route('GET', "$account/lifecycle", Access::ReadSession, $session(Scope::Read, fn ($s): Response => $lifecycle()->status($s))),
            new Route('GET', "$account/events", Access::ReadSession, $session(Scope::Read, fn ($s, $r): Response => $lifecycle()->events($s, $r))),
            new Route('POST', "$account/leases", Access::ReadSession, $session(Scope::Read, fn ($s): Response => $lifecycle()->openLease($s))),
            new Route('POST', "$account/leases/{lease_id}/renew", Access::ReadSession, $session(Scope::Read, fn ($s, $r, $p): Response => $lifecycle()->renewLease($s, $p))),
            new Route('POST', "$account/leases/{lease_id}/release", Access::ReadSession, $session(Scope::Read, fn ($s, $r, $p): Response => $lifecycle()->releaseLease($s, $p))),
        ];
    }

    /** Routes that work before any credential is checked are rate limited per client address. */
    private function admit(Access $access, Request $request): void
    {
        if ($access !== Access::PublicLimited && $access !== Access::Signature) {
            return;
        }
        $limiter = new RateLimiter(
            $this->pdo(),
            $this->clock,
            $this->config->requestsPerAddressPerMinute,
            $this->config->requestsPerMinute,
        );
        if (!$limiter->admit($request->remoteAddress)) {
            throw new ApiError(429, 'RATE_LIMITED', ['Retry-After' => (string) $limiter->secondsUntilNextWindow()]);
        }
    }

    /**
     * The one place that shuts out an account the configuration does not
     * list, on every route of an account whatever credential it takes. The
     * answer is that of an account that does not exist: a refused key would
     * make a client ask its owner for the recovery words.
     */
    private function refuseBlocked(string $accountIdHex): void
    {
        $accountId = Input::decodeHex($accountIdHex, SignedMessage::ID_LEN);
        $account = $accountId === null ? null : $this->services()->accounts->byId($accountId);
        if ($account !== null && !$this->services()->listed->contains($account)) {
            throw new ApiError(404, 'ACCOUNT_NOT_FOUND');
        }
    }

    /**
     * @throws ApiError 503 while the database's schema is not the one this
     *         code expects: between the migration of an upgrade and the
     *         switch to the new release (ADR 0014, section 4)
     */
    private function pdo(): PDO
    {
        if ($this->pdo === null) {
            $pdo = Database::connect($this->config);
            if (!(new Migrator($pdo, $this->clock, $this->serverDir . '/migrations'))->isCurrent()) {
                throw new ApiError(503, 'SERVER_UPGRADING', ['Retry-After' => '60']);
            }
            $this->pdo = $pdo;
        }
        return $this->pdo;
    }

    private function accountApi(): AccountApi
    {
        if ($this->accountApi !== null) {
            return $this->accountApi;
        }
        $services = $this->services();
        $configured = [];
        foreach ($this->config->accounts as $entry) {
            $configured[$entry->handle] = $entry;
        }
        return $this->accountApi = new AccountApi(
            $configured,
            $services->accounts,
            $services->repositories,
            $services->keys,
            $services->claims,
            $services->challenges,
            $services->sessions,
            $services->management,
        );
    }

    private function storage(): StorageServices
    {
        return $this->storage ??= new StorageServices($this->pdo(), $this->clock, $this->config, $this->services());
    }

    private function lifecycleApi(): LifecycleApi
    {
        $storage = $this->storage();
        return $this->lifecycleApi ??= new LifecycleApi(
            $this->clock,
            $this->config->deletionProtectionDays,
            $this->config->retentionEnabled,
            $storage->quotaBytes,
            $storage->lifecycle,
            $storage->versionOperations,
            $storage->closure,
            $storage->leases,
            $storage->events,
            $storage->footprint,
            $storage->usage,
            $storage->clockGuard,
            $this->services()->repositories,
        );
    }

    private function storageApi(): StorageApi
    {
        if ($this->storageApi === null) {
            $storage = $this->storage();
            $this->storageApi = new StorageApi(
                $storage->quotaBytes,
                $storage->uploads,
                $storage->versions,
                $storage->store,
                $storage->usage,
            );
        }
        return $this->storageApi;
    }

    private function services(): Services
    {
        if ($this->services !== null) {
            return $this->services;
        }
        $services = new Services($this->pdo(), $this->clock, $this->config);
        $services->sync->assertListNotLost();
        return $this->services = $services;
    }

    private function capabilities(): Response
    {
        return new Response(200, [
            'product' => 'bakkit',
            'server_id' => $this->config->serverId,
            'api_versions' => [self::API_VERSION],
            'repository_formats' => [self::REPOSITORY_FORMAT],
            'signature_algorithms' => ['ed25519'],
            'policy' => [
                'deletion_protection_days' => $this->config->deletionProtectionDays,
            ],
        ]);
    }

    /** Public and unauthenticated, so it answers yes or no and nothing else. */
    private function health(): Response
    {
        $diagnostics = new Diagnostics($this->config, $this->clock, $this->serverDir);
        foreach ($diagnostics->serving() as $check) {
            if (!$check->passed) {
                return new Response(503, ['status' => 'unavailable']);
            }
        }
        return new Response(200, ['status' => 'ok']);
    }
}
