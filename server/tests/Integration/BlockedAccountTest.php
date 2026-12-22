<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Admin\AdminCommands;
use Bakkit\Server\App;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Http\Access;
use Bakkit\Server\Tests\Support\TestClient;

/** An account whose entry was taken out of `accounts` (ADR 0008, section 1): shut out, and kept whole. */
final class BlockedAccountTest extends LifecycleTestCase
{
    private const OTHER = ['handle' => 'karel', 'alias' => 'karel'];
    private const OWNER = ['handle' => 'owner', 'alias' => ''];
    private const LISTED = ['accounts' => [self::OWNER, self::OTHER]];
    private const WITHOUT_OWNER = ['accounts' => [self::OTHER]];

    protected function setUp(): void
    {
        parent::setUp();
        $this->configure(self::LISTED);
        $this->services()->sync->apply();
    }

    public function testEveryRouteOfABlockedAccountAnswersAsIfItDidNotExist(): void
    {
        $account = $this->accountId();
        $tokens = [
            Access::ReadSession->name => $this->readToken(),
            Access::BackupSession->name => $this->backupToken($this->owner),
        ];
        $this->configure(self::WITHOUT_OWNER);

        self::assertError(404, 'ACCOUNT_NOT_FOUND', $this->get('/api/v1/accounts', ['alias' => '']));
        $seen = 0;
        foreach ((new App($this->config, $this->clock, self::serverDir()))->routes() as $route) {
            if (!str_contains($route->pattern, '{account_id}')) {
                continue;
            }
            $path = strtr($route->pattern, [
                '{account_id}' => $account,
                '{upload_id}' => str_repeat('ab', 16),
                '{type}' => '1',
                '{object_id}' => str_repeat('cd', 32),
                '{lease_id}' => str_repeat('ef', 16),
                '{key_id}' => bin2hex($this->owner->keyId(Role::Device)),
                '{version_id}' => str_repeat('12', 16),
            ]);
            $token = $tokens[$route->access->name] ?? null;
            $response = $route->method === 'GET' ? $this->get($path, [], $token) : $this->post($path, [], $token);
            self::assertError(404, 'ACCOUNT_NOT_FOUND', $response, "$route->method $route->pattern");
            $seen++;
        }
        self::assertGreaterThan(20, $seen);
    }

    public function testTheOtherAccountsGoOnAndTheEntryPutBackRestoresEverything(): void
    {
        $file = $this->change(random_bytes(16));
        $token = $this->readToken();
        $before = $this->pdo->query("SELECT * FROM accounts WHERE handle = 'owner'")->fetchAll();

        $this->configure(self::WITHOUT_OWNER);
        self::assertSame(['created' => [], 'renamed' => []], $this->services()->sync->apply());
        self::assertSame(200, $this->get('/api/v1/health')->status);
        $karel = $this->claimed('karel');
        $this->backUp($karel, $this->backupToken($karel, 'karel'), alias: 'karel');
        self::assertSame($before, $this->pdo->query("SELECT * FROM accounts WHERE handle = 'owner'")->fetchAll());

        $this->configure(self::LISTED);
        $this->assertReadable($token, $file[0]);
        $this->assertRecoverable($file);
        $this->change(random_bytes(16));
    }

    public function testAnUnclaimedBlockedAccountCannotBeClaimed(): void
    {
        $account = $this->lookup('karel');
        $this->configure(['accounts' => [self::OWNER]]);
        $body = (new TestClient())->claimBody($this->serverId(), (string) hex2bin($account['account_id']), $account['epoch']);
        self::assertError(404, 'ACCOUNT_NOT_FOUND', $this->post("/api/v1/accounts/{$account['account_id']}/claim", $body));
    }

    public function testNothingOfABlockedAccountBeginsToBeRemoved(): void
    {
        $file = $this->change(random_bytes(16));
        self::assertSame(200, $this->scheduleRemoval($file[1])->status);
        $this->configure(self::WITHOUT_OWNER);
        $this->at(60);
        self::assertSame(0, $this->cron()['versions_purging']);

        $this->configure(self::LISTED);
        $this->assertRecoverable($file);
        self::assertSame(1, $this->cron()['versions_purging'], 'listed again, its owner\'s request is carried out');
    }

    public function testTheClosureOfABlockedAccountWaits(): void
    {
        $file = $this->change(random_bytes(16));
        self::assertSame(200, $this->scheduleClosure($this->owner)->status);
        $this->configure(self::WITHOUT_OWNER);
        $this->at(60);
        self::assertSame(0, $this->cron()['closures_purging']);

        $this->configure(self::LISTED);
        $this->assertRecoverable($file);
        self::assertSame(1, $this->cron()['closures_purging']);
    }

    public function testTheRetiredRepositoryOfABlockedAccountWaits(): void
    {
        $this->change(random_bytes(16));
        self::assertNotNull($this->services()->claimReset->reset('owner'));
        $this->configure(self::WITHOUT_OWNER);
        $this->at(60);
        self::assertSame(0, $this->cron()['quarantines_purging']);

        $this->configure(self::LISTED);
        self::assertSame(1, $this->cron()['quarantines_purging']);
    }

    public function testRetentionPassesABlockedAccountOver(): void
    {
        $fileId = random_bytes(16);
        for ($i = 0; $i < 12; $i++) {
            $this->change($fileId);
            $this->clock->advanceSeconds(60);
        }
        $this->at(2);
        $this->withPolicy(self::WITHOUT_OWNER);
        self::assertSame(0, $this->cron()['versions_scheduled']);

        $this->withPolicy(self::LISTED);
        self::assertGreaterThan(0, $this->cron()['versions_scheduled']);
    }

    public function testNobodyElseGetsTheAliasOfABlockedAccount(): void
    {
        $this->configure(['accounts' => [self::OTHER, ['handle' => 'primary', 'alias' => '']]]);
        try {
            $this->services()->sync->apply();
            self::fail('gave the alias of a blocked account to a new one');
        } catch (ConfigError $error) {
            self::assertStringContainsString('belongs to the account owner', $error->getMessage());
        }
        self::assertSame(2, $this->rowCount('accounts'));
        self::assertError(404, 'ACCOUNT_NOT_FOUND', $this->get('/api/v1/accounts', ['alias' => '']));
    }

    public function testANamedOwnerIsNotRenamedWhenTheListIsLost(): void
    {
        $this->pdo->exec("DELETE FROM accounts WHERE handle = 'karel'");
        $this->configure(['accounts' => [['handle' => 'owner', 'alias' => 'me']]]);
        $this->services()->sync->apply();

        $this->configure([]);
        try {
            $this->services()->sync->apply();
            self::fail('took the name of the owner away');
        } catch (ConfigError) {
            self::assertSame('me', $this->pdo->query('SELECT alias FROM accounts')->fetchColumn());
        }
        self::assertSame(503, $this->get('/api/v1/health')->status);
    }

    public function testTheAdministratorSeesWhichAccountIsBlocked(): void
    {
        $this->configure(self::WITHOUT_OWNER);
        $lines = explode("\n", (new AdminCommands($this->pdo, $this->clock, $this->config, self::serverDir() . '/migrations'))->run(['accounts']));
        self::assertCount(2, $lines);
        self::assertStringEndsNotWith('blocked: not in config.php', $lines[0]);
        self::assertStringStartsWith('owner ', $lines[1]);
        self::assertStringEndsWith(' blocked: not in config.php', $lines[1]);
    }
}
