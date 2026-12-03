<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Http;

/** What a route demands before it does anything. Declared per route, so tests can walk the table. */
enum Access
{
    /** No credential; rate limited. */
    case PublicLimited;
    /** No credential, no rate limit: answers from configuration alone. */
    case PublicStatic;
    /** A signature over the request, checked by the handler; rate limited. */
    case Signature;
    /** A session token with the read scope (a backup token includes it). */
    case ReadSession;
    /** A session token with the backup scope. */
    case BackupSession;
}
