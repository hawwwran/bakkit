<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

/** One object of a plan request, as the client declared it. */
final readonly class PlannedObject
{
    /** @param list<ObjectRef> $children in the order of the object's plaintext */
    public function __construct(
        public ObjectRef $ref,
        public int $size,
        public string $sha256,
        public array $children,
    ) {
    }
}
