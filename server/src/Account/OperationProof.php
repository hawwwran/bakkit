<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

/**
 * What a client sends to authorize one management operation: the challenge
 * it answers, the account generation it decided on and its signature.
 */
final readonly class OperationProof
{
    public function __construct(
        public string $challengeId,
        public int $generation,
        public string $signature,
    ) {
    }
}
