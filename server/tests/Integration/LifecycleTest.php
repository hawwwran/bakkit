<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Tests\Support\TestClient;

/** A06, A07, A11 and A14: reset, rename, configuration that stops fitting, and pending closure. */
final class LifecycleTest extends AccountTestCase
{
    /** A14 */
    public function testPendingClosureStopsDevicesAndKeepsReadAndCancelWorking(): void
    {
        $owner = $this->claimed();
        $account = $this->lookup()['account_id'];
        $deviceToken = $this->token($owner, Role::Device, Scope::Backup);
        $deviceReadToken = $this->token($owner, Role::Device, Scope::Read);
        $readToken = $this->token($owner, Role::Read, Scope::Read);

        $scheduled = $this->scheduleClosure($owner);
        self::assertSame(200, $scheduled->status, json_encode($scheduled->body));
        self::assertSame('closure_pending', $this->lookup()['state']);

        // Old device tokens fail, of either scope, and the device gets no new session.
        foreach ([$deviceToken, $deviceReadToken] as $token) {
            self::assertError(401, 'AUTHENTICATION_FAILED', $this->get("/api/v1/accounts/$account/session", [], $token));
        }
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($owner, Role::Device, Scope::Backup));
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($owner, Role::Device, Scope::Read));
        // No enrollment, no second closure.
        self::assertError(409, 'ACCOUNT_STATE_FORBIDS', $this->enroll($owner, $owner->withNewDevice()));
        self::assertError(409, 'ACCOUNT_STATE_FORBIDS', $this->scheduleClosure($owner));
        // No claim either: pending closure is not a vacancy.
        self::assertError(409, 'ACCOUNT_ALREADY_CLAIMED', $this->claim(new TestClient()));

        // The read credential keeps its session and gets new ones; the envelope stays available.
        self::assertSame(200, $this->get("/api/v1/accounts/$account/session", [], $readToken)->status);
        self::assertSame(200, $this->get("/api/v1/accounts/$account/devices", [], $this->token($owner, Role::Read, Scope::Read))->status);
        self::assertSame(bin2hex($owner->envelope), $this->get("/api/v1/accounts/$account/envelope")->body['envelope']);

        $cancelled = $this->cancelClosure($owner);
        self::assertSame(200, $cancelled->status, json_encode($cancelled->body));
        self::assertSame('active', $this->lookup()['state']);

        // Cancelling brings no device back.
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->get("/api/v1/accounts/$account/session", [], $deviceToken));
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($owner, Role::Device, Scope::Backup));
        self::assertError(409, 'KEY_ALREADY_REGISTERED', $this->enroll($owner, $owner), 'a revoked key stays revoked');
        // An explicit enrollment of a new key does.
        $returning = $owner->withNewDevice();
        self::assertSame(201, $this->enroll($owner, $returning)->status);
        self::assertSame(201, $this->openSession($returning, Role::Device, Scope::Backup)->status);
        self::assertError(409, 'ACCOUNT_STATE_FORBIDS', $this->cancelClosure($owner), 'nothing to cancel');
    }

    /** A06 */
    public function testAClaimResetCutsTheOldOwnerOffAndIsolatesTheNewOne(): void
    {
        $old = $this->claimed();
        $before = $this->lookup();
        $tokens = [
            $this->token($old, Role::Device, Scope::Backup),
            $this->token($old, Role::Read, Scope::Read),
        ];
        $pending = $this->challenge($old, Role::Management, null);

        self::assertSame($old->repositoryId, $this->services()->claimReset->reset('owner'));

        $after = $this->lookup();
        self::assertSame($before['account_id'], $after['account_id']);
        self::assertSame(['unclaimed', $before['epoch'] + 1, null], [$after['state'], $after['epoch'], $after['repository_id']]);
        $account = $after['account_id'];

        // Old tokens, keys and pending authorizations are dead.
        foreach ($tokens as $token) {
            self::assertError(401, 'AUTHENTICATION_FAILED', $this->get("/api/v1/accounts/$account/session", [], $token));
        }
        foreach ([[Role::Device, Scope::Backup], [Role::Read, Scope::Read], [Role::Management, null]] as [$role, $scope]) {
            self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($old, $role, $scope));
        }
        self::assertSame(0, $this->rowCount('sessions') + $this->rowCount('challenges'));
        self::assertError(401, 'AUTHENTICATION_FAILED', $this->post("/api/v1/accounts/$account/closure/schedule", [
            'challenge_id' => $pending['challenge_id'],
            'generation' => $pending['generation'],
            'signature' => str_repeat('00', 64),
            'deletion_protection_days' => 30,
        ]));
        // The old owner's envelope is not served under the account any more.
        self::assertError(404, 'ENVELOPE_NOT_FOUND', $this->get("/api/v1/accounts/$account/envelope"));
        // The old claim does not come back as a "retry", and the old repository ID is used up.
        self::assertError(409, 'EPOCH_MISMATCH', $this->post(
            "/api/v1/accounts/$account/claim",
            $old->claimBody($this->serverId(), (string) hex2bin($account), $before['epoch']),
        ));
        self::assertError(409, 'REPOSITORY_ID_USED', $this->claim($old));
        self::assertSame('unclaimed', $this->lookup()['state'], 'a refused claim leaves nothing behind');

        $new = $this->claimed();
        self::assertSame(bin2hex($new->envelope), $this->get("/api/v1/accounts/$account/envelope")->body['envelope']);
        self::assertSame(bin2hex($new->repositoryId), $this->lookup()['repository_id']);
        foreach ([[Role::Device, Scope::Backup], [Role::Read, Scope::Read], [Role::Management, null]] as [$role, $scope]) {
            self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($old, $role, $scope), 'still out after the new claim');
        }

        // Quarantine: the retired repository and its envelope are kept, marked, and its keys revoked.
        $retired = $this->pdo->query("SELECT repository_id, envelope, retired_at FROM repositories WHERE state = 'retired'")->fetchAll();
        self::assertCount(1, $retired);
        self::assertSame([$old->repositoryId, $old->envelope], [$retired[0]['repository_id'], $retired[0]['envelope']]);
        self::assertNotNull($retired[0]['retired_at']);
        $states = $this->pdo->prepare('SELECT DISTINCT state FROM account_keys WHERE repository_id = ?');
        $states->execute([$old->repositoryId]);
        self::assertSame(['revoked'], $states->fetchAll(\PDO::FETCH_COLUMN));

        // The new claim can be reset in turn; every reset is a new epoch.
        self::assertSame($new->repositoryId, $this->services()->claimReset->reset('owner'));
        self::assertSame($before['epoch'] + 2, $this->lookup()['epoch']);
    }

    public function testResettingAnUnclaimedAccountChangesNothing(): void
    {
        $before = $this->lookup();
        self::assertNull($this->services()->claimReset->reset('owner'));
        self::assertSame($before, $this->lookup());
    }

    /** A07 */
    public function testRenamingTheOwnerKeepsItsIdentityAndKarelIsAnotherAccount(): void
    {
        $owner = $this->claimed();
        $before = $this->lookup();
        $token = $this->token($owner, Role::Read, Scope::Read);

        $this->configure(['accounts' => [
            ['handle' => 'owner', 'alias' => 'moje'],
            ['handle' => 'karel', 'alias' => 'karel'],
        ]]);
        self::assertSame(['created' => ['karel'], 'renamed' => ['owner']], $this->services()->sync->apply());

        self::assertSame($before, $this->lookup('moje'), 'same account, repository, epoch and state');
        self::assertError(404, 'ACCOUNT_NOT_FOUND', $this->get('/api/v1/accounts', ['alias' => '']));
        $envelope = $this->get("/api/v1/accounts/{$before['account_id']}/envelope");
        self::assertSame(bin2hex($owner->envelope), $envelope->body['envelope'], 'the bytes the recovery words open');
        self::assertSame(200, $this->get("/api/v1/accounts/{$before['account_id']}/session", [], $token)->status);
        self::assertSame(201, $this->openSession($owner, Role::Device, Scope::Backup, 'moje')->status, 'signatures do not contain the alias');

        $karel = $this->lookup('karel');
        self::assertNotSame($before['account_id'], $karel['account_id']);
        self::assertSame(['unclaimed', null], [$karel['state'], $karel['repository_id']]);
        self::assertError(403, 'KEY_NOT_AUTHORIZED', $this->requestChallenge($owner, Role::Device, Scope::Read, 'karel'));

        self::assertSame(['created' => [], 'renamed' => []], $this->services()->sync->apply(), 'applying again changes nothing');
    }

    public function testAliasesCanBeSwapped(): void
    {
        $this->configure(['accounts' => [['handle' => 'a', 'alias' => 'first'], ['handle' => 'b', 'alias' => 'second'], ['handle' => 'owner', 'alias' => '']]]);
        $this->services()->sync->apply();
        $first = $this->lookup('first')['account_id'];

        $this->configure(['accounts' => [['handle' => 'a', 'alias' => 'second'], ['handle' => 'b', 'alias' => 'first'], ['handle' => 'owner', 'alias' => '']]]);
        $this->services()->sync->apply();
        self::assertSame($first, $this->lookup('second')['account_id']);
    }

    /** A11: a configuration that no longer lists an account stops the server and changes nothing. */
    public function testAConfigurationThatLostAnAccountFailsClosed(): void
    {
        $this->configure(['accounts' => [
            ['handle' => 'main', 'alias' => ''],
            ['handle' => 'karel', 'alias' => 'karel'],
            ['handle' => 'owner', 'alias' => 'old'],
        ]]);
        $this->services()->sync->apply();
        $main = $this->claimed();
        $token = $this->token($main, Role::Read, Scope::Read);
        $account = $this->lookup()['account_id'];
        $rows = $this->pdo->query('SELECT * FROM accounts ORDER BY handle')->fetchAll();

        $damaged = [
            'the accounts entry is gone' => [],
            'one account is gone' => ['accounts' => [['handle' => 'main', 'alias' => ''], ['handle' => 'owner', 'alias' => 'old']]],
            'the handle was changed with the alias' => ['accounts' => [
                ['handle' => 'primary', 'alias' => ''], ['handle' => 'karel', 'alias' => 'karel'], ['handle' => 'owner', 'alias' => 'old'],
            ]],
        ];
        foreach ($damaged as $what => $overrides) {
            $this->configure($overrides);
            foreach ([
                fn () => $this->get('/api/v1/accounts', ['alias' => '']),
                fn () => $this->claim(new TestClient()),
                fn () => $this->get("/api/v1/accounts/$account/session", [], $token),
                fn () => $this->get("/api/v1/accounts/$account/envelope"),
            ] as $request) {
                try {
                    $request();
                    self::fail("served a request although $what");
                } catch (ConfigError) {
                    // index.php answers 503 SERVER_MISCONFIGURED for it.
                }
            }
            try {
                $this->services()->sync->apply();
                self::fail("synchronized although $what");
            } catch (\RuntimeException $error) {
                self::assertStringContainsString('the configuration does not list', $error->getMessage());
            }
            self::assertSame($rows, $this->pdo->query('SELECT * FROM accounts ORDER BY handle')->fetchAll(), $what);
            $health = $this->get('/api/v1/health');
            self::assertSame([503, ['status' => 'unavailable']], [$health->status, $health->body], $what);
        }
    }

    /** A11: with no accounts entry an implicit owner is made for an empty server only. */
    public function testTheImplicitOwnerIsNotRecreatedNextToExistingAccounts(): void
    {
        $this->pdo->exec('DELETE FROM accounts');
        $this->configure(['accounts' => [['handle' => 'main', 'alias' => '']]]);
        $this->services()->sync->apply();
        self::assertSame(1, $this->rowCount('accounts'));

        $this->configure([]);
        try {
            $this->services()->sync->apply();
            self::fail('created an implicit owner next to an existing account');
        } catch (\RuntimeException) {
            self::assertSame(['main'], $this->pdo->query('SELECT handle FROM accounts')->fetchAll(\PDO::FETCH_COLUMN));
        }
    }
}
