<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Install;

use Bakkit\Server\Config;
use Bakkit\Server\ConfigError;
use Bakkit\Server\Paths;

/**
 * The files of an installation on a host (ADR 0014, section 3): a private
 * base with config.php, the storage, the database's directory, the file
 * `current` and the stubs of the tools, and the published directory with
 * the page and the stub of the front controller. Nothing here opens the
 * database.
 *
 * The stubs never name a release: they read `current` on every run, so an
 * opcode cache that keeps a stub for a while, or for good, still follows
 * an upgrade. Every file is written under a temporary name and renamed into
 * place, so a request or a cron run finds the old file or the new one.
 */
final class Installer
{
    /** The page's files as this release put them into the published directory. */
    public const MANIFEST = '.bakkit-files';
    /** The tools the base gets a stub for: a cron line or a command never names a release. */
    public const TOOLS = ['cron', 'doctor', 'admin', 'migrate'];
    private const STUB_MARK = '// Written by bin/install.php of Bakkit (ADR 0014).';
    /** In the base: the directory of the release that runs. */
    private const CURRENT = 'current';
    /** In the base: held by the installer that works there. */
    private const LOCK = '.install-lock';

    /** @var ?resource the lock of the base, from lock() until the process ends */
    private $lock = null;

    private function __construct(
        public readonly string $releaseDir,
        public readonly string $baseDir,
        public readonly string $webDir,
    ) {
    }

    /**
     * Makes the base and the published directory if they are missing and
     * refuses a layout that would publish what must stay private.
     *
     * @throws InstallError
     */
    public static function prepare(string $releaseDir, string $baseDir, string $webDir): self
    {
        foreach (['--base' => $baseDir, '--web-dir' => $webDir] as $option => $dir) {
            if (!str_starts_with($dir, '/')) {
                throw new InstallError("$option must be an absolute path");
            }
        }
        $release = self::real($releaseDir);
        if (!is_dir($release . '/web') || !is_file($release . '/public/index.php')) {
            throw new InstallError("$release is not an unpacked release: web/ or public/index.php is missing");
        }
        self::makeDirectory($baseDir, 0700);
        self::makeDirectory($webDir, 0755);
        $base = self::real($baseDir);
        $web = self::real($webDir);
        if (Paths::isWithin($base, $web)) {
            throw new InstallError("the base $base is inside the published directory $web");
        }
        if (Paths::isWithin($release, $web)) {
            throw new InstallError("the release $release is inside the published directory $web; unpack it below the base");
        }
        return new self($release, $base, $web);
    }

    /**
     * Keeps every other installer out of this base until this process ends.
     *
     * @throws InstallError when another one is at work there
     */
    public function lock(): void
    {
        if ($this->lock !== null) {
            return;
        }
        if (!function_exists('flock')) {
            throw new InstallError('this PHP has flock() disabled; the installer needs it');
        }
        $handle = @fopen($this->baseDir . '/' . self::LOCK, 'c');
        if ($handle === false) {
            throw new InstallError('cannot open ' . $this->baseDir . '/' . self::LOCK);
        }
        if (!flock($handle, LOCK_EX | LOCK_NB, $busy)) {
            fclose($handle);
            throw new InstallError($busy
                ? 'another installation is at work in ' . $this->baseDir
                : 'cannot lock ' . $this->baseDir . '/' . self::LOCK . ': the filesystem does not support flock()');
        }
        $this->lock = $handle;
    }

    public function configPath(): string
    {
        return $this->baseDir . '/config.php';
    }

    /**
     * Files of the published directory this release would replace that
     * Bakkit did not put there: an installation never overwrites a site.
     *
     * @return list<string>
     */
    public function conflicts(): array
    {
        $ours = $this->installedPage();
        $conflicts = [];
        foreach ($this->page() as $file) {
            $target = $this->webDir . '/' . $file;
            if (file_exists($target) && !in_array($file, $ours, true)
                && hash_file('sha256', $target) !== hash_file('sha256', $this->releaseDir . '/web/' . $file)) {
                $conflicts[] = $target;
            }
        }
        $front = $this->webDir . '/index.php';
        if (file_exists($front) && !str_contains((string) file_get_contents($front), self::STUB_MARK)) {
            $conflicts[] = $front;
        }
        return $conflicts;
    }

    /**
     * Writes config.php once, with a new server_id. It is never replaced:
     * the server_id binds the database to this configuration. Needs lock().
     *
     * @throws InstallError
     */
    public function writeConfig(): void
    {
        $values = [
            'server_id' => 'srv_' . bin2hex(random_bytes(16)),
            'storage_dir' => $this->baseDir . '/storage',
            'published_dir' => $this->webDir,
            'database' => ['path' => $this->baseDir . '/database/bakkit.sqlite'],
            'deletion_protection_days' => 30,
            'retention' => ['enabled' => false],
            'storage' => [
                'global_limit_bytes' => 100 * 1024 * 1024 * 1024,
                'operational_reserve_bytes' => 2 * 1024 * 1024 * 1024,
            ],
        ];
        try {
            Config::fromArray($values);
        } catch (ConfigError $error) {
            throw new InstallError('the configuration would not be valid: ' . $error->getMessage());
        }
        $text = "<?php\n"
            . "// Written by bin/install.php of Bakkit and kept across upgrades. The keys\n"
            . "// are explained in config/config.example.php of the release. Never change\n"
            . "// server_id: it ties this server to its database.\n"
            . 'return ' . var_export($values, true) . ";\n";
        if ($this->lock === null) {
            throw new \LogicException('writeConfig() without lock()');
        }
        $temporary = self::temporaryFile($this->configPath(), $text, 0600);
        // rename() replaces; under the lock, nobody writes config.php between the look and the rename.
        clearstatcache(true, $this->configPath());
        if (file_exists($this->configPath()) || is_link($this->configPath()) || !@rename($temporary, $this->configPath())) {
            @unlink($temporary);
            throw new InstallError($this->configPath() . ' exists already or cannot be written');
        }
    }

    /** @throws InstallError */
    public function ensureStorage(Config $config): void
    {
        foreach (['storage_dir' => $config->storageDir, 'the database' => dirname($config->databasePath)] as $what => $dir) {
            self::makeDirectory($dir, 0700);
            $real = self::real($dir);
            if (Paths::isWithin($real, $this->webDir)) {
                throw new InstallError("$what $real is inside the published directory $this->webDir");
            }
        }
    }

    /**
     * Puts this release's page into the published directory and removes the
     * files of the page before it that this one no longer has.
     *
     * @return int files written
     * @throws InstallError when a file would replace one of the site's
     */
    public function copyPage(): int
    {
        $conflicts = $this->conflicts();
        if ($conflicts !== []) {
            throw new InstallError('these files were not put there by Bakkit; move them away or choose another --web-dir: ' . implode(', ', $conflicts));
        }
        $before = $this->installedPage();
        $page = $this->page();
        foreach ($page as $file) {
            $target = $this->webDir . '/' . $file;
            self::makeDirectory(dirname($target), 0755);
            self::replace($target, (string) file_get_contents($this->releaseDir . '/web/' . $file), 0644);
        }
        foreach (array_diff($before, $page) as $gone) {
            @unlink($this->webDir . '/' . $gone);
        }
        self::replace($this->webDir . '/' . self::MANIFEST, implode("\n", $page) . "\n", 0644);
        return count($page);
    }

    /**
     * Makes this release the one the published directory and the tools run:
     * `current` in one rename, then the stubs. The stubs are the same in
     * every release, and a first installation's must find `current`.
     */
    public function activate(): void
    {
        self::replace($this->baseDir . '/' . self::CURRENT, $this->releaseDir . "\n", 0600);
        self::replace($this->webDir . '/index.php', $this->stub('public/index.php'), 0644);
        foreach (self::TOOLS as $tool) {
            self::replace($this->baseDir . "/$tool.php", $this->stub("bin/$tool.php"), 0600);
        }
    }

    /** The release the installation runs now, if there is one. */
    public function currentRelease(): ?string
    {
        $current = @file_get_contents($this->baseDir . '/' . self::CURRENT);
        return $current === false || trim($current) === '' ? null : trim($current);
    }

    private function stub(string $file): string
    {
        $current = var_export($this->baseDir . '/' . self::CURRENT, true);
        return "<?php\n" . self::STUB_MARK . "\n"
            . "// The release it runs is named in $current, read on every run.\n"
            . '$bakkitConfig = ' . var_export($this->configPath(), true) . ";\n"
            . "require trim((string) file_get_contents($current)) . " . var_export('/' . $file, true) . ";\n";
    }

    /** @return list<string> the release's page, relative and sorted */
    private function page(): array
    {
        $source = $this->releaseDir . '/web';
        $files = [];
        $entries = new \RecursiveIteratorIterator(new \RecursiveDirectoryIterator($source, \FilesystemIterator::SKIP_DOTS));
        foreach ($entries as $entry) {
            if ($entry instanceof \SplFileInfo && $entry->isFile()) {
                $files[] = substr($entry->getPathname(), strlen($source) + 1);
            }
        }
        sort($files, SORT_STRING);
        return $files;
    }

    /** @return list<string> what the manifest of the page in place lists, as far as it is a name below the directory */
    private function installedPage(): array
    {
        $manifest = @file($this->webDir . '/' . self::MANIFEST, FILE_IGNORE_NEW_LINES | FILE_SKIP_EMPTY_LINES);
        if ($manifest === false) {
            return [];
        }
        return array_values(array_filter(
            $manifest,
            // Only names as copyPage() writes them: another spelling of a
            // file of the new page would remove it.
            static fn (string $file): bool => !str_starts_with($file, '/') && !str_contains($file, "\0")
                && array_intersect(['', '.', '..'], explode('/', $file)) === [],
        ));
    }

    /** @throws InstallError */
    private static function replace(string $path, string $content, int $mode): void
    {
        $temporary = self::temporaryFile($path, $content, $mode);
        if (!@rename($temporary, $path)) {
            @unlink($temporary);
            throw new InstallError("cannot write $path");
        }
    }

    /** @throws InstallError */
    private static function temporaryFile(string $path, string $content, int $mode): string
    {
        $temporary = $path . '.install-' . bin2hex(random_bytes(6));
        $handle = @fopen($temporary, 'xb');
        if ($handle === false) {
            throw new InstallError("cannot write beside $path");
        }
        // The mode before the content: config.php is the server's identity and settings.
        $written = chmod($temporary, $mode) && fwrite($handle, $content) === strlen($content) && fflush($handle);
        fclose($handle);
        if (!$written) {
            @unlink($temporary);
            throw new InstallError("cannot write beside $path");
        }
        return $temporary;
    }

    /** @throws InstallError */
    private static function makeDirectory(string $dir, int $mode): void
    {
        if (!is_dir($dir) && !@mkdir($dir, $mode, true) && !is_dir($dir)) {
            throw new InstallError("cannot make the directory $dir");
        }
    }

    /** @throws InstallError */
    private static function real(string $path): string
    {
        $real = realpath($path);
        if ($real === false) {
            throw new InstallError("$path does not exist");
        }
        return $real;
    }
}
