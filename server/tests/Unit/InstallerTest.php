<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Config;
use Bakkit\Server\Install\InstallError;
use Bakkit\Server\Install\Installer;
use Bakkit\Server\Tests\TestEnvironment;
use PHPUnit\Framework\TestCase;

final class InstallerTest extends TestCase
{
    private string $home;

    protected function setUp(): void
    {
        $this->home = TestEnvironment::temporaryDirectory();
    }

    protected function tearDown(): void
    {
        TestEnvironment::removeDirectory($this->home);
    }

    /** @param array<string, string> $page */
    private function release(string $name, array $page): string
    {
        $dir = "$this->home/bakkit/releases/$name";
        $files = [
            'public/index.php' => "<?php \$GLOBALS['ran'] = ['$name', \$bakkitConfig];\n",
            'public/cron.php' => "<?php \$GLOBALS['cron'] = ['$name', \$bakkitBase, \$bakkitWebDir];\n",
            'bin/cron.php' => "<?php\n",
        ];
        foreach ($files + $page as $file => $content) {
            @mkdir(dirname("$dir/$file"), 0755, true);
            file_put_contents("$dir/$file", $content);
        }
        return $dir;
    }

    private function install(string $release): Installer
    {
        return Installer::prepare($release, "$this->home/bakkit", "$this->home/public_html/bakkit");
    }

    public function testAFreshInstallationWritesConfigurationPageAndStubs(): void
    {
        $release = $this->release('one', ['web/index.html' => 'page one', 'web/.htaccess' => 'rules', 'web/wasm/engine.wasm' => 'wasm']);
        $installer = $this->install($release);
        self::assertNull($installer->currentRelease());

        $installer->lock();
        $installer->writeConfig();
        self::assertSame(0600, fileperms($installer->configPath()) & 0777);
        $config = Config::fromFile($installer->configPath());
        self::assertMatchesRegularExpression('/\Asrv_[0-9a-f]{32}\z/', $config->serverId);
        self::assertSame("$this->home/bakkit/storage", $config->storageDir);
        self::assertSame("$this->home/public_html/bakkit", $config->publishedDir);
        self::assertSame("$this->home/bakkit/database/bakkit.sqlite", $config->databasePath);
        $installer->ensureStorage($config);
        self::assertSame(0700, fileperms($config->storageDir) & 0777);
        self::assertSame(0700, fileperms(dirname($config->databasePath)) & 0777);

        self::assertSame(3, $installer->copyPage());
        $web = "$this->home/public_html/bakkit";
        self::assertSame('page one', file_get_contents("$web/index.html"));
        self::assertSame('wasm', file_get_contents("$web/wasm/engine.wasm"));
        self::assertSame(".htaccess\nindex.html\nwasm/engine.wasm\n", file_get_contents("$web/" . Installer::MANIFEST));

        $installer->activate();
        self::assertSame($release, $installer->currentRelease());
        (static function (string $stub): void {
            require $stub;
        })("$web/index.php");
        self::assertSame(['one', $installer->configPath()], $GLOBALS['ran']);
        self::assertSame("$release\n", file_get_contents("$this->home/bakkit/current"));
        foreach (Installer::TOOLS as $tool) {
            self::assertStringContainsString("'/bin/$tool.php'", (string) file_get_contents("$this->home/bakkit/$tool.php"));
        }
        self::assertSame([], glob("$web/*.install-*") ?: [], 'no temporary file is left');
        self::assertSame([], glob("$this->home/bakkit/*.install-*") ?: [], 'no temporary file is left');
    }

    public function testConfigurationIsNeverReplaced(): void
    {
        $installer = $this->install($this->release('one', ['web/index.html' => 'page']));
        try {
            $installer->writeConfig();
            self::fail('a configuration was written without the lock');
        } catch (\LogicException) {
        }
        $installer->lock();
        $installer->writeConfig();
        $written = file_get_contents($installer->configPath());
        try {
            $installer->writeConfig();
            self::fail('a second configuration was written');
        } catch (InstallError) {
        }
        self::assertSame($written, file_get_contents($installer->configPath()));
        self::assertSame([], glob("$this->home/bakkit/*.install-*") ?: [], 'no temporary file is left');
    }

    public function testOneInstallerAtATimeWorksInABase(): void
    {
        $release = $this->release('one', ['web/index.html' => 'page']);
        $first = $this->install($release);
        $first->lock();
        try {
            $this->install($release)->lock();
            self::fail('a second installer got the lock');
        } catch (InstallError $error) {
            self::assertStringContainsString('another installation', $error->getMessage());
        }
        $first->unlock();
        $this->install($release)->lock();
    }

    public function testAnUpgradeReplacesThePageAndTakesAwayWhatTheNewOneLacks(): void
    {
        $one = $this->install($this->release('one', ['web/index.html' => 'page one', 'web/old.js' => 'old']));
        $one->copyPage();
        $one->activate();
        $two = $this->install($this->release('two', ['web/index.html' => 'page two', 'web/new.js' => 'new']));
        self::assertSame($one->releaseDir, $two->currentRelease());
        self::assertSame([], $two->conflicts());

        $web = "$this->home/public_html/bakkit";
        $stub = file_get_contents("$web/index.php");
        $two->copyPage();
        $two->activate();
        self::assertSame($stub, file_get_contents("$web/index.php"), 'the stub names no release, so a cached one still follows');
        self::assertSame('page two', file_get_contents("$web/index.html"));
        self::assertFileDoesNotExist("$web/old.js");
        self::assertSame('new', file_get_contents("$web/new.js"));
        self::assertSame($two->releaseDir, $two->currentRelease());
    }

    public function testFilesOfTheSiteAreNeverOverwritten(): void
    {
        $web = "$this->home/public_html";
        mkdir($web);
        file_put_contents("$web/index.html", 'the site');
        file_put_contents("$web/index.php", '<?php echo "the site";');
        file_put_contents("$web/cron.php", '<?php echo "the site\'s own";');
        $installer = Installer::prepare($this->release('one', ['web/index.html' => 'page']), "$this->home/bakkit", $web);
        self::assertSame(["$web/index.html", "$web/index.php", "$web/cron.php"], $installer->conflicts());
        try {
            $installer->copyPage();
            self::fail('the site was overwritten');
        } catch (InstallError $error) {
            self::assertStringContainsString("$web/index.html", $error->getMessage());
        }
        self::assertSame('the site', file_get_contents("$web/index.html"));
    }

    public function testALayoutThatWouldPublishPrivateFilesIsRefused(): void
    {
        $release = $this->release('one', ['web/index.html' => 'page']);
        $cases = [
            'base inside the published directory' => [$release, "$this->home/public_html/bakkit", "$this->home/public_html"],
            'release inside the published directory' => [$release, "$this->home/private", "$this->home/bakkit"],
            'relative path' => [$release, 'bakkit', "$this->home/public_html"],
            'not a release' => ["$this->home", "$this->home/private", "$this->home/public_html"],
        ];
        foreach ($cases as $case => [$from, $base, $web]) {
            try {
                Installer::prepare($from, $base, $web);
                self::fail("accepted: $case");
            } catch (InstallError) {
                self::addToAssertionCount(1);
            }
        }
    }

    public function testStorageInsideThePublishedDirectoryIsRefused(): void
    {
        $installer = $this->install($this->release('one', ['web/index.html' => 'page']));
        $config = TestEnvironment::config("$this->home/public_html/bakkit/storage");
        $this->expectException(InstallError::class);
        $installer->ensureStorage($config);
    }

    public function testADatabaseInsideThePublishedDirectoryIsRefused(): void
    {
        $installer = $this->install($this->release('one', ['web/index.html' => 'page']));
        $config = TestEnvironment::config("$this->home/bakkit/storage", [
            'database' => ['path' => "$this->home/public_html/bakkit/database/bakkit.sqlite"],
        ]);
        $this->expectException(InstallError::class);
        $this->expectExceptionMessage('the database');
        $installer->ensureStorage($config);
    }

    /** The list of the page's files is the one thing an upgrade removes by; it cannot point outside. */
    public function testATamperedListOfFilesRemovesNothingOutsideThePublishedDirectory(): void
    {
        $one = $this->install($this->release('one', ['web/index.html' => 'page one']));
        $one->copyPage();
        $web = "$this->home/public_html/bakkit";
        file_put_contents("$this->home/keep.txt", 'mine');
        file_put_contents("$web/" . Installer::MANIFEST, "index.html\n../../keep.txt\n$this->home/keep.txt\n./index.html\n.//index.html\n");

        $this->install($this->release('two', ['web/index.html' => 'page two']))->copyPage();
        self::assertSame('mine', file_get_contents("$this->home/keep.txt"));
        // Another spelling of a file of the new page does not remove it.
        self::assertSame('page two', file_get_contents("$web/index.html"));
    }

    public function testTheCronStubRunsTheReleaseThatNextNamesAndOtherwiseTheCurrentOne(): void
    {
        $one = $this->install($this->release('one', ['web/index.html' => 'page']));
        $one->copyPage();
        $one->activate();
        $two = $this->release('two', ['web/index.html' => 'page']);
        $web = "$this->home/public_html/bakkit";
        $stub = "$web/cron.php";
        $ran = static function (string $stub): array {
            require $stub;
            return $GLOBALS['cron'];
        };
        self::assertSame(['one', $one->baseDir, $web], $ran($stub));

        file_put_contents("$this->home/bakkit/next", "two\n");
        self::assertSame(['two', $one->baseDir, $web], $ran($stub));
        self::assertSame($two, Installer::pendingRelease($one->baseDir));

        // The release that runs takes a `next` that names nothing to run, and reports it.
        foreach (['missing', '..', '.', "\n"] as $next) {
            file_put_contents("$this->home/bakkit/next", $next);
            self::assertSame(['one', $one->baseDir, $web], $ran($stub), $next);
        }
        file_put_contents("$this->home/bakkit/next", 'two');

        // A stub uploaded before the first installation names the base from where it lies.
        file_put_contents($stub, Installer::cronStub('../../bakkit'));
        [$release, $base] = $ran($stub);
        self::assertSame(['two', $one->baseDir], [$release, realpath($base)]);
    }

    public function testActivatingAReleaseTakesNextAway(): void
    {
        $one = $this->install($this->release('one', ['web/index.html' => 'page']));
        $this->release('two', ['web/index.html' => 'page']);
        // Uploaded before install.php of `one` ran from a shell: not installed over it afterwards.
        file_put_contents("$this->home/bakkit/next", 'two');
        $one->copyPage();
        $one->activate();
        self::assertFileDoesNotExist("$this->home/bakkit/next");

        file_put_contents("$this->home/bakkit/next", 'one');
        $one->activate();
        self::assertFileDoesNotExist("$this->home/bakkit/next");
        self::assertNull(Installer::pendingRelease($one->baseDir));
        self::assertStringContainsString('Require all denied', (string) file_get_contents("$this->home/bakkit/.htaccess"));
    }

    public function testABaseThatHoldsThePublishedDirectoryIsNotClosedToTheWeb(): void
    {
        $installer = Installer::prepare($this->release('one', ['web/index.html' => 'page']), "$this->home/bakkit", "$this->home/bakkit/www");
        $installer->copyPage();
        $installer->activate();
        self::assertFileDoesNotExist("$this->home/bakkit/.htaccess", 'it would deny the page');
    }

    public function testNextMustNameAReleaseInReleases(): void
    {
        $this->release('one', ['web/index.html' => 'page']);
        foreach (['../one', 'missing', '..'] as $next) {
            file_put_contents("$this->home/bakkit/next", $next);
            try {
                Installer::pendingRelease("$this->home/bakkit");
                self::fail("next = $next was taken");
            } catch (InstallError $error) {
                self::assertStringContainsString('not a directory of releases/', $error->getMessage());
            }
        }
    }
}
