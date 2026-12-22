<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Integration;

use Bakkit\Server\Admin\AdminCommands;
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

        // The same release asked for again: the installation is finished again.
        file_put_contents("$this->base/next", "one\n");
        $this->allowTheNextRun();
        self::assertSame('upgraded', $this->cron($one)->run());
        self::assertFileDoesNotExist("$this->base/next");
    }

    /** Puts an `accounts` entry into config.php, as the owner edits it. */
    private function listAccounts(string $accounts): void
    {
        $path = "$this->base/config.php";
        $config = (string) preg_replace("/^  'accounts' => .*\n/m", '', (string) file_get_contents($path));
        file_put_contents($path, preg_replace('/\);\s*\z/', "  'accounts' => $accounts,\n);\n", $config));
        if (function_exists('opcache_invalidate')) {
            opcache_invalidate($path, true);
        }
    }

    /** @return array<string, string> alias by handle */
    private function accounts(): array
    {
        $pdo = Database::connect(Config::fromFile("$this->base/config.php"));
        return $pdo->query('SELECT handle, alias FROM accounts ORDER BY handle')->fetchAll(\PDO::FETCH_KEY_PAIR);
    }

    public function testARunAppliesTheAccountsOfTheConfiguration(): void
    {
        $one = $this->upload('one');
        file_put_contents("$this->base/next", 'one');
        $this->cron($one)->run();
        self::assertSame(['owner' => ''], $this->accounts());

        $this->listAccounts("[['handle' => 'owner', 'alias' => 'me'], ['handle' => 'karel', 'alias' => 'karel']]");
        $this->allowTheNextRun();
        self::assertSame('ran', $this->cron($one)->run());
        self::assertSame(['karel' => 'karel', 'owner' => 'me'], $this->accounts());

        // Accounts that cannot be applied are left as they are, and the rest of the run goes on.
        $this->listAccounts("[['handle' => 'owner', 'alias' => 'karel']]");
        $before = $this->heartbeat();
        $this->clock->advanceSeconds(3600);
        $this->allowTheNextRun();
        $log = "$this->home/php-errors.log";
        $logged = ini_set('error_log', $log);
        try {
            self::assertSame('ran', $this->cron($one)->run());
        } finally {
            ini_set('error_log', (string) $logged);
        }
        self::assertSame(['karel' => 'karel', 'owner' => 'me'], $this->accounts());
        self::assertNotSame($before, $this->heartbeat());
        self::assertStringContainsString('accounts were not changed: the alias "karel" belongs', (string) file_get_contents($log));
    }

    public function testAccountsThatCannotBeAppliedDoNotStopAnUpgradeHalfWay(): void
    {
        $one = $this->upload('one');
        file_put_contents("$this->base/next", 'one');
        $this->cron($one)->run();

        $this->listAccounts("[['handle' => 'primary', 'alias' => '']]");
        $two = $this->upload('two');
        file_put_contents("$this->base/next", 'two');
        $this->allowTheNextRun();
        $logged = ini_set('error_log', "$this->home/php-errors.log");
        try {
            self::assertSame('upgraded', $this->cron($two)->run());
        } finally {
            ini_set('error_log', (string) $logged);
        }
        self::assertSame("$two\n", file_get_contents("$this->base/current"));
        self::assertSame(['owner' => ''], $this->accounts());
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

    /** A release installed by the cron address, with an administrator's request uploaded beside it. */
    private function installedWithRequest(string $request): string
    {
        $one = $this->upload('one');
        file_put_contents("$this->base/next", "one\n");
        self::assertSame('upgraded', $this->cron($one)->run());
        $this->requestAdmin($request);
        return $one;
    }

    /** As uploaded a while ago: a request of this very moment waits for a later call. */
    private function requestAdmin(string $request): void
    {
        file_put_contents("$this->base/" . WebCron::ADMIN_REQUEST, "$request\n");
        touch("$this->base/" . WebCron::ADMIN_REQUEST, time() - WebCron::ADMIN_REQUEST_SETTLES_SECONDS);
        $this->allowTheNextRun();
    }

    private function adminResult(): string
    {
        return (string) file_get_contents("$this->base/" . WebCron::ADMIN_RESULT);
    }

    public function testAnAdministratorsRequestIsCarriedOutOnceAndWhatBecameOfItIsKept(): void
    {
        $one = $this->installedWithRequest('accounts');
        self::assertSame('ran', $this->cron($one)->run());
        self::assertFileDoesNotExist("$this->base/" . WebCron::ADMIN_REQUEST);
        $result = $this->adminResult();
        self::assertMatchesRegularExpression(
            '/^== 2026-01-01T12:00:00Z accounts\nowner alias="" state=unclaimed epoch=\d+ account_id=[0-9a-f]{32}\n$/',
            $result,
        );
        self::assertSame(0600, fileperms("$this->base/" . WebCron::ADMIN_RESULT) & 0777);

        $this->allowTheNextRun();
        self::assertSame('ran', $this->cron($one)->run());
        self::assertSame($result, $this->adminResult(), 'a request is carried out once');

        $requests = [
            'reset-claim owner --yes' => 'the account was not claimed; nothing changed',
            "accept-clock\n  --yes" => 'removal was not stopped; the clock mark was set to now',
            'reset-claim owner' => 'refused: usage: ' . AdminCommands::USAGE,
            'reset-claim nobody --yes' => 'failed: no account with the handle "nobody"',
            'accounts' . str_repeat(' ', 1100) => 'refused: the request is longer than 1024 bytes',
        ];
        foreach ($requests as $request => $outcome) {
            $this->requestAdmin($request);
            self::assertSame('ran', $this->cron($one)->run(), $request);
            $recorded = trim((string) preg_replace('/\s+/', ' ', $request));
            self::assertStringEndsWith("== 2026-01-01T12:00:00Z $recorded\n$outcome\n", $this->adminResult());
        }
        self::assertNotNull($this->heartbeat(), 'cron ran after each request');
    }

    public function testARequestStillBeingUploadedWaitsForALaterCall(): void
    {
        $one = $this->installedWithRequest('accounts');
        file_put_contents("$this->base/" . WebCron::ADMIN_REQUEST, "reset-claim ow");
        self::assertSame('ran', $this->cron($one)->run());
        self::assertFileExists("$this->base/" . WebCron::ADMIN_REQUEST);
        self::assertFileDoesNotExist("$this->base/" . WebCron::ADMIN_RESULT);

        file_put_contents("$this->base/" . WebCron::ADMIN_REQUEST, "accounts\n");
        touch("$this->base/" . WebCron::ADMIN_REQUEST, time() - WebCron::ADMIN_REQUEST_SETTLES_SECONDS);
        $this->allowTheNextRun();
        self::assertSame('ran', $this->cron($one)->run());
        self::assertStringStartsWith('== 2026-01-01T12:00:00Z accounts', $this->adminResult());
    }

    public function testARequestWhoseOutcomeCannotBeKeptStopsNeitherCronNorTheNextCall(): void
    {
        $one = $this->installedWithRequest('accept-clock --yes');
        mkdir("$this->base/" . WebCron::ADMIN_RESULT);
        $log = "$this->home/php-errors.log";
        $before = ini_set('error_log', $log);
        try {
            self::assertSame('ran', $this->cron($one)->run());
            self::assertNotNull($this->heartbeat(), 'cron ran');
            self::assertFileExists("$this->base/" . WebCron::ADMIN_REQUEST . '.taken');

            // Moved aside before the record that fails again: not tried at every call.
            $this->allowTheNextRun();
            self::assertSame('ran', $this->cron($one)->run());
            self::assertFileDoesNotExist("$this->base/" . WebCron::ADMIN_REQUEST . '.taken');
            self::assertFileExists("$this->base/" . WebCron::ADMIN_REQUEST . '.interrupted');
        } finally {
            ini_set('error_log', (string) $before);
        }
        self::assertSame(2, substr_count((string) file_get_contents($log), "administrator's request: cannot write"));
    }

    public function testARequestThatARunCutShortTookIsNotCarriedOutAgain(): void
    {
        $one = $this->installedWithRequest('accounts');
        rename("$this->base/" . WebCron::ADMIN_REQUEST, "$this->base/" . WebCron::ADMIN_REQUEST . '.taken');
        file_put_contents("$this->base/" . WebCron::ADMIN_REQUEST . '.taken', "reset-claim owner --yes\n");

        self::assertSame('ran', $this->cron($one)->run());
        self::assertFileDoesNotExist("$this->base/" . WebCron::ADMIN_REQUEST . '.taken');
        self::assertFileDoesNotExist("$this->base/" . WebCron::ADMIN_REQUEST . '.interrupted');
        self::assertSame(
            "== 2026-01-01T12:00:00Z reset-claim owner --yes\ninterrupted before its outcome was kept; not carried out again\n",
            $this->adminResult(),
        );
    }
}
