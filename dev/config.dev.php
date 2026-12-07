<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

// Local development stack only.
return [
    'server_id' => 'srv_de0000000000000000000000000000de',
    'storage_dir' => '/var/lib/bakkit/storage',
    'database' => ['path' => '/var/lib/bakkit/database/bakkit.sqlite'],
    'deletion_protection_days' => 30,
    'storage' => ['global_limit_bytes' => 8 << 30, 'operational_reserve_bytes' => 256 << 20],
    // One account per client test that claims one (crates/agent/tests/account_flows.rs,
    // storage_flows.rs and agent_flows.rs) and one for each command line check of scripts/verify;
    // "owner" with the empty alias is the single account of an ordinary server, and "desk" is
    // for trying the background agent by hand (README.md).
    'accounts' => [
        ['handle' => 'owner', 'alias' => ''],
        ['handle' => 'race', 'alias' => 'race'],
        ['handle' => 'replay', 'alias' => 'replay'],
        ['handle' => 'recovery', 'alias' => 'recovery'],
        ['handle' => 'closure', 'alias' => 'closure'],
        ['handle' => 'backup', 'alias' => 'backup'],
        ['handle' => 'quota', 'alias' => 'quota', 'quota_bytes' => 4 << 20],
        ['handle' => 'canary', 'alias' => 'canary'],
        ['handle' => 'empty', 'alias' => 'empty'],
        ['handle' => 'resave', 'alias' => 'resave'],
        ['handle' => 'lifecycle', 'alias' => 'lifecycle'],
        ['handle' => 'exit', 'alias' => 'exit'],
        ['handle' => 'cli', 'alias' => 'cli'],
        ['handle' => 'agent_roots', 'alias' => 'agent-roots'],
        ['handle' => 'agent_save', 'alias' => 'agent-save'],
        ['handle' => 'agent_overflow', 'alias' => 'agent-overflow'],
        ['handle' => 'agent_mount', 'alias' => 'agent-mount'],
        ['handle' => 'agent_offline', 'alias' => 'agent-offline'],
        ['handle' => 'agent_rollback', 'alias' => 'agent-rollback'],
        ['handle' => 'agent_closure', 'alias' => 'agent-closure'],
        ['handle' => 'agent_keyring', 'alias' => 'agent-keyring'],
        ['handle' => 'agent_removal', 'alias' => 'agent-removal'],
        ['handle' => 'agent_sleep', 'alias' => 'agent-sleep'],
        ['handle' => 'agent_spool', 'alias' => 'agent-spool'],
        ['handle' => 'agent_cli', 'alias' => 'agent-cli'],
        ['handle' => 'agent_service', 'alias' => 'agent-service'],
        ['handle' => 'window_flow', 'alias' => 'window-flow'],
        ['handle' => 'agent_quota', 'alias' => 'agent-quota', 'quota_bytes' => 4 << 20],
        // The browser checks of scripts/browser-flows, one account per check that changes one;
        // web-roles is the live test of what the browser's read session may do (W02).
        ['handle' => 'web', 'alias' => 'web'],
        ['handle' => 'web_batches', 'alias' => 'web-batches'],
        ['handle' => 'web_inject', 'alias' => 'web-inject'],
        ['handle' => 'web_cancel', 'alias' => 'web-cancel'],
        ['handle' => 'web_history', 'alias' => 'web-history'],
        ['handle' => 'web_exit', 'alias' => 'web-exit'],
        ['handle' => 'web_broken', 'alias' => 'web-broken'],
        ['handle' => 'web_lock', 'alias' => 'web-lock'],
        ['handle' => 'web_roles', 'alias' => 'web-roles'],
        ['handle' => 'web_stream', 'alias' => 'web-stream'],
        ['handle' => 'web_large', 'alias' => 'web-large', 'quota_bytes' => 6 << 30],
        ['handle' => 'drill', 'alias' => 'drill'],
        // scripts/stress, its default of three accounts.
        ['handle' => 'stress_1', 'alias' => 'stress-1'],
        ['handle' => 'stress_2', 'alias' => 'stress-2'],
        ['handle' => 'stress_3', 'alias' => 'stress-3'],
        // crates/agent/tests/soak.rs, from scripts/soak and scripts/verify.
        ['handle' => 'soak', 'alias' => 'soak'],
        ['handle' => 'desk', 'alias' => 'desk'],
    ],
    // The verifier and the client tests send bursts from one address.
    'rate_limits' => ['per_address_per_minute' => 100000, 'total_per_minute' => 100000],
];
