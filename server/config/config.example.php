<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

/*
 * Copy to config.php (or point the BAKKIT_CONFIG environment variable at a
 * file outside the web root) and fill in. Never commit the real file.
 */
return [
    // Generate once and never change: php -r 'echo "srv_", bin2hex(random_bytes(16)), "\n";'
    'server_id' => 'srv_00000000000000000000000000000000',

    // Absolute path outside the directory the web server publishes.
    'storage_dir' => '/home/example/private/bakkit-data',

    // The directory the web server publishes the page from, as
    // bin/install.php recorded it. doctor checks that the code and
    // storage_dir lie outside it; without it, the release's own public/.
    // 'published_dir' => '/home/example/public_html/bakkit',

    // The SQLite database, a file outside the published directory. Its
    // directory must be writable: SQLite keeps its write-ahead log and the
    // lock of the log beside the file.
    'database' => ['path' => '/home/example/private/bakkit-database/bakkit.sqlite'],

    // Days before any committed data may be physically removed: 14 to 30.
    'deletion_protection_days' => 30,

    // Whether old versions leave the normal history by themselves: the last
    // ten of the current 24 hours, one per earlier day for 30 days and one
    // older stay, the others wait out deletion_protection_days and are then
    // removed. Off, every version stays until its owner asks for its removal.
    'retention' => ['enabled' => false],

    // How much free space of the disk that holds storage_dir is left alone
    // for the database, logs and recovery: below it the server takes no new
    // uploads and still serves everything else. Other applications on the
    // same hosting can fill the disk too; the reserve is what notices that.
    // `global_limit_bytes` is the most all accounts together may store;
    // without it there is no limit. The free space PHP sees on shared hosting
    // can be the whole machine's: set the limit there if your plan has one.
    'storage' => [
        // 'global_limit_bytes' => 100 * 1024 * 1024 * 1024,
        'operational_reserve_bytes' => 2 * 1024 * 1024 * 1024,
    ],

    // Who may have an account. Leave this out for a single-user server: it
    // then has one account with the handle "owner" and the empty alias. A
    // list added later must name that account too, or it is blocked.
    //
    // `handle` ties an entry to its account for good; never change it.
    // `alias` is the public name people type and may change. The next cron
    // run applies new entries and changed aliases. To give the single
    // account a name later, list it with the handle "owner".
    //
    // Taking an entry out blocks its account at once: no backup, no restore,
    // no claim. Its data is kept, still counts towards global_limit_bytes,
    // and is served again when the entry with the same handle is back. The
    // list itself must stay once it names anyone: without it the server
    // refuses to serve.
    // `quota_bytes` is the most an account may store, pending deletions
    // included; without it an account may use what the server has.
    //
    // 'accounts' => [
    //     ['handle' => 'owner', 'alias' => 'me'],
    //     ['handle' => 'karel', 'alias' => 'karel', 'claimable' => true, 'quota_bytes' => 20 * 1024 * 1024 * 1024],
    // ],

    // Requests per minute to the routes that work before authentication
    // (account lookup, envelope, challenge, claim, session): per client
    // address and for all addresses together. These are the defaults.
    //
    // 'rate_limits' => ['per_address_per_minute' => 60, 'total_per_minute' => 600],
];
