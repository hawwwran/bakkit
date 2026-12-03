<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

/** One version of a commit request. A tombstone has a zero manifest ID and digest. */
final readonly class VersionRequest
{
    public const KIND_CONTENT = 1;
    public const KIND_TOMBSTONE = 2;

    public function __construct(
        public string $versionId,
        public string $fileId,
        public string $rootId,
        public int $kind,
        public string $manifestId,
        public string $referenceDigest,
    ) {
    }
}
