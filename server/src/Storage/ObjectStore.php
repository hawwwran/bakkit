<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Storage;

/**
 * The files of ADR 0009, section 4: staging files of open uploads and
 * published objects. Paths come from validated IDs only. Nothing here opens
 * a published object for writing, and publishing cannot replace one.
 *
 * Publishing is a rename(), which would replace an existing name. It does
 * not because every writer of a repository's final names holds that
 * repository's lock, its account row, and looks before it renames. link()
 * would not need the lock, but shared hosts disable it.
 */
final class ObjectStore
{
    private const COPY_BLOCK = 256 * 1024;

    /**
     * @param ?\Closure(): int $freeBytes free space of the storage filesystem; tests replace it
     */
    public function __construct(
        private readonly string $storageDir,
        private readonly ?\Closure $freeBytes = null,
    ) {
    }

    public function freeBytes(): int
    {
        if ($this->freeBytes !== null) {
            return ($this->freeBytes)();
        }
        $free = @disk_free_space($this->storageDir);
        return $free === false ? 0 : (int) $free;
    }

    /**
     * Copies at most `$size` bytes of `$input` into a new staging file of
     * the upload and flushes it to disk.
     *
     * Every call writes a file of its own. A staging file becomes the
     * published object when it is renamed, so a second request for the same
     * object must never open the first one's file.
     *
     * @param resource $input
     * @return ?array{path: string, length: int, sha256: string} what was
     *         written (one byte more than `$size` means the input was
     *         longer); null when the file could not be written, e.g. because
     *         the disk is full
     */
    public function stage(string $uploadId, ObjectRef $ref, $input, int $size): ?array
    {
        $path = sprintf('%s/%d-%s.%s', $this->stagingDir($uploadId), $ref->type, $ref->hex(), bin2hex(random_bytes(8)));
        if (!is_dir(dirname($path)) && !@mkdir(dirname($path), 0700, true) && !is_dir(dirname($path))) {
            return null;
        }
        // 'x' refuses a name that exists.
        $file = @fopen($path, 'xb');
        if ($file === false) {
            return null;
        }
        $hash = hash_init('sha256');
        $length = 0;
        $complete = false;
        try {
            // One byte beyond the plan is enough to know the body is too long.
            while ($length <= $size) {
                $block = fread($input, min(self::COPY_BLOCK, $size + 1 - $length));
                if ($block === false || $block === '') {
                    break;
                }
                if (@fwrite($file, $block) !== strlen($block)) {
                    return null;
                }
                hash_update($hash, $block);
                $length += strlen($block);
            }
            $complete = fflush($file) && fsync($file);
        } finally {
            fclose($file);
            if (!$complete) {
                @unlink($path);
            }
        }
        return $complete ? ['path' => $path, 'length' => $length, 'sha256' => hash_final($hash, true)] : null;
    }

    /** @param string $stagedPath as `stage()` returned it */
    public function discardStaged(string $stagedPath): void
    {
        @unlink($stagedPath);
    }

    /**
     * Gives the staged file its final name. False when that name exists
     * already: the object there stays as it is, and so does the staged file.
     * The caller holds the repository's lock.
     *
     * @param string $stagedPath as `stage()` returned it
     * @throws \RuntimeException when the file cannot be published for another reason
     */
    public function publish(string $stagedPath, string $repositoryId, ObjectRef $ref): bool
    {
        $final = $this->objectPath($repositoryId, $ref);
        if (!is_dir(dirname($final)) && !@mkdir(dirname($final), 0700, true) && !is_dir(dirname($final))) {
            throw new \RuntimeException('cannot create the object directory');
        }
        clearstatcache(true, $final);
        if (file_exists($final) || is_link($final)) {
            return false;
        }
        // Between filesystems PHP's rename() copies, and a crash would leave part of a file under the final name.
        $from = @stat(dirname($stagedPath));
        $to = @stat(dirname($final));
        if ($from === false || $to === false || $from['dev'] !== $to['dev']) {
            throw new \RuntimeException('staging and objects are not on one filesystem');
        }
        if (!@rename($stagedPath, $final)) {
            throw new \RuntimeException('cannot publish the object file');
        }
        return true;
    }

    /**
     * Whether staging/ and objects/, or the storage directory in place of
     * one not made yet, are on one device, as `publish()` needs. A mount
     * deeper in either tree is not seen here.
     */
    public function onOneFilesystem(): bool
    {
        $devices = [];
        foreach (['staging', 'objects'] as $part) {
            $path = "$this->storageDir/$part";
            // A link to nothing, such as an unmounted disk, is no part not made yet.
            $stat = file_exists($path) || is_link($path) ? @stat($path) : @stat($this->storageDir);
            if ($stat === false) {
                return false;
            }
            $devices[] = $stat['dev'];
        }
        return $devices[0] === $devices[1];
    }

    /** @return ?array{size: int, sha256: string} of the published file, null when there is none */
    public function describe(string $repositoryId, ObjectRef $ref): ?array
    {
        $path = $this->objectPath($repositoryId, $ref);
        $size = @filesize($path);
        $sha256 = $size === false ? false : @hash_file('sha256', $path, true);
        return $size === false || $sha256 === false ? null : ['size' => $size, 'sha256' => $sha256];
    }

    /** Whether any object directory is there: a new database beside them would not know them. */
    public function holdsObjects(): bool
    {
        $objects = $this->storageDir . '/objects';
        $entries = @scandir($objects);
        // A directory that cannot be read may hold objects as well.
        return $entries === false ? file_exists($objects) : array_diff($entries, ['.', '..']) !== [];
    }

    public function exists(string $repositoryId, ObjectRef $ref): bool
    {
        return is_file($this->objectPath($repositoryId, $ref));
    }

    /** The length of the published file, null when there is none. */
    public function size(string $repositoryId, ObjectRef $ref): ?int
    {
        $path = $this->objectPath($repositoryId, $ref);
        clearstatcache(true, $path);
        $size = is_file($path) ? @filesize($path) : false;
        return $size === false ? null : $size;
    }

    public function objectPath(string $repositoryId, ObjectRef $ref): string
    {
        $hex = $ref->hex();
        return sprintf('%s/objects/%s/%d/%s/%s', $this->storageDir, bin2hex($repositoryId), $ref->type, substr($hex, 0, 2), $hex);
    }

    /** True when the file is gone afterwards, also when it was not there. */
    public function delete(string $repositoryId, ObjectRef $ref): bool
    {
        $path = $this->objectPath($repositoryId, $ref);
        return @unlink($path) || !file_exists($path);
    }

    /** Removes the directories of a repository whose objects are gone. Files that are still there stay. */
    public function removeRepository(string $repositoryId): void
    {
        $root = $this->storageDir . '/objects/' . bin2hex($repositoryId);
        foreach (self::sorted($root) as $type) {
            foreach (self::sorted("$root/$type") as $shard) {
                @rmdir("$root/$type/$shard");
            }
            @rmdir("$root/$type");
        }
        @rmdir($root);
    }

    /** Removes every staging file of the upload. True when nothing is left. */
    public function removeStaging(string $uploadId): bool
    {
        $dir = $this->stagingDir($uploadId);
        foreach (@scandir($dir) ?: [] as $entry) {
            if ($entry !== '.' && $entry !== '..') {
                @unlink($dir . '/' . $entry);
            }
        }
        return !is_dir($dir) || @rmdir($dir);
    }

    /** @return list<string> upload IDs that have a staging directory, at most `$limit` */
    public function stagedUploads(int $limit): array
    {
        $uploads = [];
        foreach (@scandir($this->storageDir . '/staging') ?: [] as $entry) {
            if (strlen($entry) === 32 && preg_match('/\A[0-9a-f]+\z/', $entry) === 1) {
                $uploads[] = (string) hex2bin($entry);
                if (count($uploads) === $limit) {
                    break;
                }
            }
        }
        return $uploads;
    }

    /**
     * Published files in a stable order, starting after `$after`, as
     * repository, object and modification time. For the reconciler's walk.
     *
     * @return \Generator<string, array{string, ObjectRef, int}> keyed by a cursor to continue from
     */
    public function publishedFiles(string $after = ''): \Generator
    {
        $root = $this->storageDir . '/objects';
        foreach (self::sorted($root) as $repository) {
            foreach (self::sorted("$root/$repository") as $type) {
                foreach (self::sorted("$root/$repository/$type") as $shard) {
                    if (strcmp("$repository/$type/$shard/\xff", $after) < 0) {
                        continue;
                    }
                    foreach (self::sorted("$root/$repository/$type/$shard") as $name) {
                        $cursor = "$repository/$type/$shard/$name";
                        $ref = ctype_digit($type) ? ObjectRef::fromHex((int) $type, $name) : null;
                        $repositoryId = strlen($repository) === 32 && ctype_xdigit($repository) ? hex2bin($repository) : false;
                        if (strcmp($cursor, $after) <= 0 || $ref === null || $repositoryId === false) {
                            continue;
                        }
                        yield $cursor => [$repositoryId, $ref, (int) @filemtime("$root/$cursor")];
                    }
                }
            }
        }
    }

    /** @return list<string> */
    private static function sorted(string $dir): array
    {
        $entries = array_values(array_diff(@scandir($dir) ?: [], ['.', '..']));
        sort($entries, SORT_STRING);
        return $entries;
    }

    private function stagingDir(string $uploadId): string
    {
        return $this->storageDir . '/staging/' . bin2hex($uploadId);
    }
}
