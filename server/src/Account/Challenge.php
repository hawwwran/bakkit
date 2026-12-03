<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

use Bakkit\Server\Auth\ChallengeBinding;
use Bakkit\Server\Auth\Scope;

/** One row of `challenges`. A null scope means the challenge is for an operation. */
final readonly class Challenge
{
    public function __construct(
        public string $challengeId,
        public string $accountId,
        public string $repositoryId,
        public int $epoch,
        public string $keyId,
        public ?Scope $scope,
        public string $nonce,
        public int $expiresAt,
    ) {
    }

    public function binding(string $serverId): ChallengeBinding
    {
        return new ChallengeBinding(
            $serverId,
            $this->accountId,
            $this->repositoryId,
            $this->epoch,
            $this->keyId,
            $this->challengeId,
            $this->nonce,
            $this->expiresAt,
        );
    }
}
