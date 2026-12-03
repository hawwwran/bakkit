<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

/** A first claim as the client sent it. All values are raw bytes of checked length. */
final readonly class ClaimRequest
{
    public function __construct(
        public int $epoch,
        public string $repositoryId,
        public string $idempotencyId,
        public string $managementPublicKey,
        public string $readPublicKey,
        public string $devicePublicKey,
        public string $envelope,
        public string $managementSignature,
        public string $readSignature,
        public string $deviceSignature,
    ) {
    }
}
