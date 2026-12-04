<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Config;
use Bakkit\Server\Database;
use Bakkit\Server\Install\InstallError;
use Bakkit\Server\Install\Installer;
use Bakkit\Server\Install\WebCron;
use Bakkit\Server\ServerState;
use Bakkit\Server\Tests\FixedClock;
use Bakkit\Server\Tests\TestEnvironment;
use PHPUnit\Framework\TestCase;

/** The cron address on a host without a shell (ADR 0014, section 4a). */
final class WebCronTest extends TestCase
{
    private string $home;
    private string $base;
    private string $web;
    private FixedClock $clock;

    protected function setUp(): void
    {
        $this->home = TestEnvironment::temporaryDirectory();
        $this->base = "$this->home/bakkit";
        $this->web = "$this->home/public_html";
        mkdir($this->web);
        $this->clock = new FixedClock('2026-01-01T12:00:00Z');
    }

    protected function tearDown(): void
    {
        TestEnvironment::removeDirectory($this->home);
    }

    /** A release as an upload leaves it: the server's migrations, a page and the list of sums. */
    private function upload(string $name, string $page = 'page'): string
    {
        $dir = "$this->base/releases/$name";
        $files = ['public/index.php' => "<?php\n", 'web/index.html' => $page, 'VERSION' => "$name\n"];
        foreach (glob(dirname(__DIR__, 2) . '/migrations/*.php') ?: [] as $migration) {
            $files['migrations/' . basename($migration)] = (string) file_get_contents($migration);
        }
        $sums = '';
        foreach ($files as $file => $content) {
            @mkdir(dirname("$dir/$file"), 0755, true);
            file_put_contents("$dir/$file", $content);
            $sums .= hash('sha256', $content) . "  $file\n";
        }
        file_put_contents("$dir/" . Installer::SUMS, $sums);
        return (string) realpath($dir);
    }

    private function cron(string $release): WebCron
    {
        return new WebCron((string) realpath($this->base), (string) realpath($this->web), $release, $this->clock);
    }

    private function allowTheNextRun(): void
    {
        touch("$this->base/.cron-ran", time() - WebCron::MIN_INTERVAL_SECONDS - 1);
    }

    private function heartbeat(): ?string
    {
        $pdo = Database::connect(Config::fromFile("$this->base/config.php"));
        return (new ServerState($pdo, $this->clock))->get(ServerState::CRON_HEARTBEAT);
    }

    public function testTheReleaseThatNextNamesIsInstalledAndCronRuns(): void
    {
        $one = $this->upload('one');
        file_put_contents("$this->base/next", "one\n");

        self::assertSame('upgraded', $this->cron($one)->run());
        self::assertSame("$one\n", file_get_contents("$this->base/current"));
        self::assertFileDoesNotExist("$this->base/next");
        self::assertSame('page', file_get_contents("$this->web/index.html"));
        self::assertStringContainsString(var_export((string) realpath($this->base), true), (string) file_get_contents("$this->web/cron.php"));
        self::assertStringContainsString('Require all denied', (string) file_get_contents("$this->base/.htaccess"));
        self::assertNotNull($this->heartbeat());

        $this->allowTheNextRun();
        self::assertSame('ran', $this->cron($one)->run());

        // The same release asked for again: the installation is finished again, which is how
        // a host without a shell applies a change of `accounts`.
        file_put_contents("$this->base/next", "one\n");
        $this->allowTheNextRun();
        self::assertSame('upgraded', $this->cron($one)->run());
        self::assertFileDoesNotExist("$this->base/next");
    }

    public function testAnUpgradeMovesTheInstallationAndKeepsItsServer(): void
    {
        $one = $this->upload('one');
        file_put_contents("$this->base/next", 'one');
        $this->cron($one)->run();
        $serverId = Config::fromFile("$this->base/config.php")->serverId;

        $two = $this->upload('two', 'page two');
        file_put_contents("$this->base/next", 'two');
        $this->allowTheNextRun();
        self::assertSame('upgraded', $this->cron($two)->run());
        self::assertSame("$two\n", file_get_contents("$this->base/current"));
        self::assertSame('page two', file_get_contents("$this->web/index.html"));
        self::assertSame($serverId, Config::fromFile("$this->base/config.php")->serverId);
        self::assertDirectoryExists($one, 'the release before stays for going back');
    }

    public function testCallsWithinAMinuteAreSkipped(): void
    {
        $one = $this->upload('one');
        file_put_contents("$this->base/next", 'one');
        self::assertSame('upgraded', $this->cron($one)->run());
        $before = $this->heartbeat();
        $this->clock->advanceSeconds(30);
        self::assertSame('skipped', $this->cron($one)->run());
        self::assertSame($before, $this->heartbeat(), 'a skipped call runs nothing');

        // A time of the last run in the future comes from a clock that went back: it stops nothing.
        touch("$this->base/.cron-ran", time() + 3600);
        self::assertSame('ran', $this->cron($one)->run());
    }

    public function testARunAtWorkMakesAnotherCallSkip(): void
    {
        $one = $this->upload('one');
        file_put_contents("$this->base/next", 'one');
        $this->cron($one)->run();
        $this->allowTheNextRun();

        $held = fopen("$this->base/.cron-lock", 'c');
        self::assertNotFalse($held);
        self::assertTrue(flock($held, LOCK_EX | LOCK_NB));
        try {
            self::assertSame('skipped', $this->cron($one)->run());
        } finally {
            fclose($held);
        }
        self::assertSame('ran', $this->cron($one)->run());
    }

    public function testAReleaseWhoseFilesDifferFromItsSumsIsNotInstalled(): void
    {
        $one = $this->upload('one');
        file_put_contents("$one/web/index.html", 'cut off');
        file_put_contents("$this->base/next", 'one');
        try {
            $this->cron($one)->run();
            self::fail('a damaged release was installed');
        } catch (InstallError $error) {
            self::assertStringContainsString('web/index.html', $error->getMessage());
        }
        self::assertFileDoesNotExist("$this->base/current");
        self::assertFileDoesNotExist("$this->base/config.php");
        self::assertFileExists("$this->base/next", 'the upload can be finished and the next run installs it');

        unlink("$one/" . Installer::SUMS);
        $this->allowTheNextRun();
        $this->expectExceptionMessage(Installer::SUMS);
        $this->cron($one)->run();
    }

    public function testANewerNextIsLeftForTheNextRun(): void
    {
        $one = $this->upload('one');
        $two = $this->upload('two');
        file_put_contents("$two/public/cron.php", "<?php\n");
        file_put_contents("$this->base/next", 'two');
        try {
            $this->cron($one)->run();
            self::fail('the release that runs took a newer next');
        } catch (InstallError $error) {
            self::assertStringContainsString('the next call takes it', $error->getMessage());
        }

        // A release without the cron address, which the stub then does not run, is never taken: that is said.
        unlink("$two/public/cron.php");
        $this->allowTheNextRun();
        $this->expectExceptionMessage('the cron address cannot install it');
        $this->cron($one)->run();
    }
}
