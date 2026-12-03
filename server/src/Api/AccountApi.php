<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Api;

use Bakkit\Server\Account\Account;
use Bakkit\Server\Account\Accounts;
use Bakkit\Server\Account\AccountState;
use Bakkit\Server\Account\Challenges;
use Bakkit\Server\Account\ClaimRequest;
use Bakkit\Server\Account\Claims;
use Bakkit\Server\Account\ConfiguredAccount;
use Bakkit\Server\Account\Key;
use Bakkit\Server\Account\Keys;
use Bakkit\Server\Account\Management;
use Bakkit\Server\Account\OperationProof;
use Bakkit\Server\Account\Repositories;
use Bakkit\Server\Account\Session;
use Bakkit\Server\Account\Sessions;
use Bakkit\Server\ApiError;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Http\Input;
use Bakkit\Server\Http\Request;
use Bakkit\Server\Http\Response;

/**
 * The account, session and device routes (ADR 0008, section 7): JSON in,
 * JSON out, binary values as lowercase hex. What a request may do is decided
 * in the services; this class only translates.
 */
final class AccountApi
{
    /** @param array<string, ConfiguredAccount> $configured by handle */
    public function __construct(
        private readonly array $configured,
        private readonly Accounts $accounts,
        private readonly Repositories $repositories,
        private readonly Keys $keys,
        private readonly Claims $claims,
        private readonly Challenges $challenges,
        private readonly Sessions $sessions,
        private readonly Management $management,
    ) {
    }

    public function lookup(Request $request): Response
    {
        $alias = $request->query['alias'] ?? null;
        if ($alias === null || preg_match(ConfiguredAccount::ALIAS_PATTERN, $alias) !== 1) {
            throw ApiError::invalidRequest();
        }
        $account = $this->accounts->byAlias($alias);
        if ($account === null) {
            throw new ApiError(404, 'ACCOUNT_NOT_FOUND');
        }
        return new Response(200, self::describe($account));
    }

    /** @param array<string, string> $path */
    public function claim(Request $request, array $path): Response
    {
        $account = $this->account($path);
        if (!($this->configured[$account->handle]->claimable ?? false)) {
            throw new ApiError(403, 'CLAIM_NOT_PERMITTED');
        }
        $input = Input::fromRequest($request);
        $signatures = $input->object('signatures');
        $outcome = $this->claims->claim($account, new ClaimRequest(
            $input->int('epoch', 1),
            $input->hex('repository_id', SignedMessage::ID_LEN),
            $input->hex('idempotency_id', SignedMessage::ID_LEN),
            $input->hex('management_public_key', SignedMessage::PUBLIC_KEY_LEN),
            $input->hex('read_public_key', SignedMessage::PUBLIC_KEY_LEN),
            $input->hex('device_public_key', SignedMessage::PUBLIC_KEY_LEN),
            self::envelopeFrom($input),
            $signatures->hex('management', SignedMessage::SIGNATURE_LEN),
            $signatures->hex('read', SignedMessage::SIGNATURE_LEN),
            $signatures->hex('device', SignedMessage::SIGNATURE_LEN),
        ));
        return new Response($outcome['created'] ? 201 : 200, self::describe($outcome['account']) + [
            'generation' => $outcome['account']->generation,
            'device_key_id' => bin2hex($outcome['device_key_id']),
        ]);
    }

    /** @param array<string, string> $path */
    public function envelope(Request $request, array $path): Response
    {
        $account = $this->account($path);
        $envelope = $this->repositories->envelope($account);
        if ($envelope === null) {
            throw new ApiError(404, 'ENVELOPE_NOT_FOUND');
        }
        return new Response(200, [
            'account_id' => bin2hex($account->accountId),
            'repository_id' => bin2hex((string) $account->repositoryId),
            'epoch' => $account->epoch,
            'envelope' => bin2hex($envelope),
        ]);
    }

    /** @param array<string, string> $path */
    public function challenge(Request $request, array $path): Response
    {
        $account = $this->account($path);
        $input = Input::fromRequest($request);
        $keyId = $input->hex('key_id', SignedMessage::ID_LEN);
        $scope = match ($input->string('purpose')) {
            'session' => Scope::fromName($input->string('scope')) ?? throw ApiError::invalidRequest(),
            'operation' => null,
            default => throw ApiError::invalidRequest(),
        };
        $key = $account->repositoryId === null ? null : $this->keys->find($account->repositoryId, $keyId);
        if ($key === null || !self::mayAsk($account, $key, $scope)) {
            throw new ApiError(403, 'KEY_NOT_AUTHORIZED');
        }
        $challenge = $this->challenges->issue($account, $key, $scope);
        return new Response(201, [
            'challenge_id' => bin2hex($challenge->challengeId),
            'nonce' => bin2hex($challenge->nonce),
            'expires_at' => $challenge->expiresAt,
            'repository_id' => bin2hex($challenge->repositoryId),
            'epoch' => $challenge->epoch,
            'generation' => $account->generation,
        ]);
    }

    /** @param array<string, string> $path */
    public function openSession(Request $request, array $path): Response
    {
        $input = Input::fromRequest($request);
        $grant = $this->sessions->open(
            self::id($path, 'account_id'),
            $input->hex('challenge_id', SignedMessage::ID_LEN),
            $input->hex('signature', SignedMessage::SIGNATURE_LEN),
        );
        return new Response(201, [
            'token' => bin2hex($grant['token']),
            'scope' => $grant['scope']->name(),
            'expires_at' => $grant['expires_at'],
        ]);
    }

    public function session(Session $session): Response
    {
        return new Response(200, [
            'account_id' => bin2hex($session->account->accountId),
            'repository_id' => bin2hex((string) $session->account->repositoryId),
            'account_state' => $session->account->state->value,
            'generation' => $session->account->generation,
            'key_id' => bin2hex($session->keyId),
            'role' => $session->role->label(),
            'scope' => $session->scope->name(),
            'expires_at' => $session->expiresAt,
        ]);
    }

    public function devices(Session $session): Response
    {
        $devices = array_map(
            static fn (Key $key): array => [
                'key_id' => bin2hex($key->keyId),
                'state' => $key->active ? 'active' : 'revoked',
                'created_at' => $key->createdAt,
            ],
            $this->keys->devices((string) $session->account->repositoryId),
        );
        return new Response(200, ['generation' => $session->account->generation, 'devices' => $devices]);
    }

    /** @param array<string, string> $path */
    public function enrollDevice(Request $request, array $path): Response
    {
        $input = Input::fromRequest($request);
        $outcome = $this->management->enrollDevice(
            self::id($path, 'account_id'),
            self::proof($input),
            $input->hex('device_public_key', SignedMessage::PUBLIC_KEY_LEN),
        );
        return new Response(201, [
            'device_key_id' => bin2hex($outcome['device_key_id']),
            'generation' => $outcome['generation'],
        ]);
    }

    /** @param array<string, string> $path */
    public function revokeDevice(Request $request, array $path): Response
    {
        return new Response(200, $this->management->revokeDevice(
            self::id($path, 'account_id'),
            self::proof(Input::fromRequest($request)),
            self::id($path, 'key_id'),
        ));
    }

    /** @param array<string, string> $path */
    public function scheduleClosure(Request $request, array $path): Response
    {
        $input = Input::fromRequest($request);
        return new Response(200, $this->management->scheduleClosure(
            self::id($path, 'account_id'),
            self::proof($input),
            $input->int('deletion_protection_days', 0, 0xffffffff),
        ) + ['state' => AccountState::ClosurePending->value]);
    }

    /** @param array<string, string> $path */
    public function cancelClosure(Request $request, array $path): Response
    {
        return new Response(200, $this->management->cancelClosure(
            self::id($path, 'account_id'),
            self::proof(Input::fromRequest($request)),
        ) + ['state' => AccountState::Active->value]);
    }

    /** The session a bearer token stands for, when it covers what the route needs. */
    public function authenticate(Request $request, string $accountIdHex, Scope $required): Session
    {
        $accountId = Input::decodeHex($accountIdHex, SignedMessage::ID_LEN);
        $token = $request->bearerToken();
        $session = $accountId === null || $token === null ? null : $this->sessions->authenticate($accountId, $token);
        if ($session === null) {
            throw new ApiError(401, 'AUTHENTICATION_FAILED', ['WWW-Authenticate' => 'Bearer']);
        }
        if (!$session->scope->covers($required)) {
            throw new ApiError(403, 'SCOPE_NOT_SUFFICIENT');
        }
        return $session;
    }

    /** Whether to hand this key a challenge at all; the same rules are checked again when it is answered. */
    private static function mayAsk(Account $account, Key $key, ?Scope $scope): bool
    {
        if ($scope !== null) {
            return Sessions::mayOpen($account, $key, $scope);
        }
        return $key->active && $key->role->maySignOperations() && $account->state !== AccountState::Unclaimed;
    }

    /** @param array<string, string> $path */
    private function account(array $path): Account
    {
        $account = $this->accounts->byId(self::id($path, 'account_id'));
        if ($account === null) {
            throw new ApiError(404, 'ACCOUNT_NOT_FOUND');
        }
        return $account;
    }

    /** @param array<string, string> $path */
    private static function id(array $path, string $name): string
    {
        return Input::decodeHex($path[$name] ?? null, SignedMessage::ID_LEN) ?? throw new ApiError(404, 'NOT_FOUND');
    }

    private static function proof(Input $input): OperationProof
    {
        return new OperationProof(
            $input->hex('challenge_id', SignedMessage::ID_LEN),
            $input->int('generation'),
            $input->hex('signature', SignedMessage::SIGNATURE_LEN),
        );
    }

    /** The envelope's length is the claim's to judge; here it only has to be hex of a sane size. */
    private static function envelopeFrom(Input $input): string
    {
        $hex = $input->string('envelope');
        return Input::decodeHex($hex, intdiv(strlen($hex), 2)) ?? throw ApiError::invalidRequest();
    }

    /** @return array<string, mixed> */
    private static function describe(Account $account): array
    {
        return [
            'account_id' => bin2hex($account->accountId),
            'epoch' => $account->epoch,
            'state' => $account->state->value,
            'repository_id' => $account->repositoryId === null ? null : bin2hex($account->repositoryId),
        ];
    }
}
