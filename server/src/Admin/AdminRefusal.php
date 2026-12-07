<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Admin;

/**
 * An administrator's command that was not carried out: nothing changed.
 * Its code is the exit status `bin/admin.php` ends with.
 */
final class AdminRefusal extends \RuntimeException
{
}
