<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

use Bakkit\Server\Auth\Canonical;

/** D(object) of ADR 0009, section 2. */
final class ReferenceDigest
{
    public const LENGTH = 32;

    /** @param list<array{ObjectRef, string}> $children each with its own digest, in the object's order */
    public static function of(ObjectRef $object, array $children): string
    {
        $encoded = (new Canonical('bakkit/v1/references'))
            ->u8($object->type)
            ->bytes($object->id)
            ->u32(count($children));
        foreach ($children as [$child, $digest]) {
            $encoded->u8($child->type)->bytes($child->id)->fixed($digest, self::LENGTH);
        }
        return hash('sha256', $encoded->finish(), true);
    }

    public static function ofLeaf(ObjectRef $object): string
    {
        return self::of($object, []);
    }
}
