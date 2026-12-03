<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Auth;

/** Everything a challenge ties a signature to. All values come from the server. */
final readonly class ChallengeBinding
{
    public function __construct(
        public string $serverId,
        public string $accountId,
        public string $repositoryId,
        public int $epoch,
        public string $keyId,
        public string $challengeId,
        public string $nonce,
        public int $expiresAt,
    ) {
    }
}
