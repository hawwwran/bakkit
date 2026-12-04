<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Diagnostics;

/**
 * The server as a browser reaches it (`bin/doctor.php --url`): what the
 * command line cannot see, because the web server's own rules decide it.
 * The API must answer, the page must carry its security headers, the
 * WebAssembly must have its type, and nothing private may be handed out.
 */
final class WebChecks
{
    /** What the page's Content-Security-Policy cannot do without (ADR 0013). */
    public const POLICY_PARTS = [
        "default-src 'none'",
        "script-src 'self' 'wasm-unsafe-eval'",
        "connect-src 'self'",
        "frame-ancestors 'none'",
    ];
    /**
     * Names that answer when the base or a release was unpacked into the
     * published directory, or the web server hands out dot files.
     */
    public const PRIVATE_PATHS = [
        '.htaccess', '.bakkit-files', 'config.php', 'config/config.php', 'storage/', 'database/bakkit.sqlite', 'database/bakkit.sqlite-wal', 'database/bakkit.sqlite-shm',
        'src/bootstrap.php', 'bin/install.php', 'migrations/', 'releases/',
    ];

    /**
     * @param \Closure(string, int=): (array{status: int, headers: array<string, string>, body: string}|string) $fetch
     *        the answer to a GET within a time limit in seconds, header names in lowercase, or why there is none
     */
    public function __construct(private readonly string $url, private readonly \Closure $fetch)
    {
    }

    public static function overHttp(string $url): self
    {
        return new self(rtrim($url, '/') . '/', self::get(...));
    }

    /** @return list<Check> */
    public function all(): array
    {
        return [$this->health(), $this->page(), $this->wasm(), $this->cronAddress(), $this->privatePaths()];
    }

    private function health(): Check
    {
        $answer = ($this->fetch)($this->url . 'api/v1/health');
        if (is_string($answer)) {
            return new Check('web-health', false, $this->url . 'api/v1/health: ' . $answer);
        }
        $ok = $answer['status'] === 200 && json_decode($answer['body'], true) === ['status' => 'ok'];
        return new Check('web-health', $ok, $ok
            ? 'the API answers at ' . $this->url . 'api/v1/'
            : 'api/v1/health answered ' . $answer['status'] . ($answer['status'] === 404 ? ': are requests to api/ passed to index.php (mod_rewrite)?' : ''));
    }

    private function page(): Check
    {
        $answer = ($this->fetch)($this->url);
        if (is_string($answer)) {
            return new Check('web-page', false, $this->url . ': ' . $answer);
        }
        if ($answer['status'] !== 200) {
            return new Check('web-page', false, 'the page answered ' . $answer['status']);
        }
        $policy = $answer['headers']['content-security-policy'] ?? '';
        $missing = array_values(array_filter(self::POLICY_PARTS, static fn (string $part): bool => !str_contains($policy, $part)));
        if ($missing !== []) {
            return new Check('web-page', false, 'the page has no Content-Security-Policy with ' . implode('; ', $missing) . ' (mod_headers?)');
        }
        foreach (['x-content-type-options' => 'nosniff', 'referrer-policy' => 'no-referrer'] as $header => $value) {
            if (strtolower($answer['headers'][$header] ?? '') !== $value) {
                return new Check('web-page', false, "the page has no $header: $value");
            }
        }
        return new Check('web-page', true, 'the page is served with its Content-Security-Policy and headers');
    }

    private function wasm(): Check
    {
        $answer = ($this->fetch)($this->url . 'wasm/bakkit_wasm_bg.wasm');
        if (is_string($answer)) {
            return new Check('web-wasm', false, 'wasm/bakkit_wasm_bg.wasm: ' . $answer);
        }
        $type = strtolower(trim(explode(';', $answer['headers']['content-type'] ?? '')[0]));
        $ok = $answer['status'] === 200 && $type === 'application/wasm';
        return new Check('web-wasm', $ok, $ok
            ? 'the recovery engine is served as application/wasm'
            : 'wasm/bakkit_wasm_bg.wasm answered ' . $answer['status'] . ' as "' . $type . '"; browsers refuse WebAssembly of another type');
    }

    /**
     * A call of the cron address is a cron run (ADR 0014, section 4a), or
     * the installation that `next` asks for: it is given the time PHP gives it.
     */
    private function cronAddress(): Check
    {
        $answer = ($this->fetch)($this->url . 'cron.php', 330);
        if (is_string($answer)) {
            return new Check('web-cron', false, 'cron.php: ' . $answer);
        }
        $word = trim($answer['body']);
        $ok = $answer['status'] === 200 && in_array($word, ['ran', 'upgraded', 'skipped'], true);
        return new Check('web-cron', $ok, $ok
            ? 'the cron address ' . $this->url . 'cron.php answers'
            : 'cron.php answered ' . $answer['status'] . match (true) {
                str_contains($answer['body'], '<?php') => ' with its source: PHP does not run it (see the web server rules of docs/deploy.md)',
                $word === 'failed' => ': the run failed; the server log says why',
                default => '',
            });
    }

    private function privatePaths(): Check
    {
        $served = [];
        foreach (self::PRIVATE_PATHS as $path) {
            $answer = ($this->fetch)($this->url . $path);
            if (is_string($answer)) {
                return new Check('web-private', false, $path . ': ' . $answer);
            }
            if ($answer['status'] >= 200 && $answer['status'] < 300) {
                $served[] = $path;
            }
        }
        return $served === []
            ? new Check('web-private', true, 'none of ' . implode(', ', self::PRIVATE_PATHS) . ' is served')
            : new Check('web-private', false, 'served although private: ' . implode(', ', $served));
    }

    /** @return array{status: int, headers: array<string, string>, body: string}|string */
    private static function get(string $url, int $timeout = 10): array|string
    {
        if (!filter_var(ini_get('allow_url_fopen'), FILTER_VALIDATE_BOOLEAN)) {
            return 'allow_url_fopen is off in this PHP, so it cannot fetch the page; check from another computer';
        }
        $context = stream_context_create(['http' => [
            'method' => 'GET',
            'ignore_errors' => true,
            'follow_location' => 0,
            'timeout' => $timeout,
            'header' => "User-Agent: bakkit-doctor\r\n",
        ]]);
        $body = @file_get_contents($url, false, $context, 0, 64 * 1024 * 1024);
        $lines = http_get_last_response_headers();
        if ($body === false || $lines === null || $lines === []) {
            return 'no answer';
        }
        $status = preg_match('#^HTTP/\S+ (\d{3})#', $lines[0], $match) === 1 ? (int) $match[1] : 0;
        $headers = [];
        foreach (array_slice($lines, 1) as $line) {
            $parts = explode(':', $line, 2);
            if (count($parts) === 2) {
                $headers[strtolower(trim($parts[0]))] = trim($parts[1]);
            }
        }
        return ['status' => $status, 'headers' => $headers, 'body' => $body];
    }
}
