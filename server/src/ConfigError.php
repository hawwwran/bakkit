<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server;

/** The configuration is missing or invalid; the server must refuse to serve. */
final class ConfigError extends \RuntimeException
{
}
