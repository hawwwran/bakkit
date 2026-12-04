<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Install;

/** An installation that cannot go on; the message says what to change. */
final class InstallError extends \RuntimeException
{
}
