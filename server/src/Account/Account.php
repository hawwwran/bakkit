<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Account;

/** One row of `accounts`. IDs are raw bytes. */
final readonly class Account
{
    public function __construct(
        public string $accountId,
        public string $handle,
        public string $alias,
        public AccountState $state,
        public int $epoch,
        public int $generation,
        public ?string $repositoryId,
        public ?string $claimIdempotencyId,
        public ?string $claimRequest,
    ) {
    }

    /** @param array<string, mixed> $row */
    public static function fromRow(array $row): self
    {
        return new self(
            (string) $row['account_id'],
            (string) $row['handle'],
            (string) $row['alias'],
            AccountState::from((string) $row['state']),
            (int) $row['epoch'],
            (int) $row['generation'],
            $row['repository_id'] === null ? null : (string) $row['repository_id'],
            $row['claim_idempotency_id'] === null ? null : (string) $row['claim_idempotency_id'],
            $row['claim_request'] === null ? null : (string) $row['claim_request'],
        );
    }
}
