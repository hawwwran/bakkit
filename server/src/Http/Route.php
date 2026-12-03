<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Http;

final readonly class Route
{
    /**
     * @param string $pattern path with `{name}` placeholders; a placeholder
     *        stands for one run of lowercase hex digits
     * @param \Closure(Request, array<string, string>): Response $handler
     */
    public function __construct(
        public string $method,
        public string $pattern,
        public Access $access,
        public \Closure $handler,
    ) {
    }

    /** @return ?array<string, string> the placeholder values when the path matches */
    public function match(string $path): ?array
    {
        $regex = preg_replace('/\\\\\{([a-z_]+)\\\\\}/', '(?<$1>[0-9a-f]{1,64})', preg_quote($this->pattern, '#'));
        if (preg_match('#\A' . $regex . '\z#', $path, $match) !== 1) {
            return null;
        }
        return array_filter($match, is_string(...), ARRAY_FILTER_USE_KEY);
    }
}
