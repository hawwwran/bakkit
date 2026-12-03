<?php
// SPDX-License-Identifier: AGPL-3.0-or-later
declare(strict_types=1);

namespace Bakkit\Server\Tests\Unit;

use Bakkit\Server\Auth\ChallengeBinding;
use Bakkit\Server\Auth\Operation;
use Bakkit\Server\Auth\Role;
use Bakkit\Server\Auth\Scope;
use Bakkit\Server\Auth\SignedMessage;
use Bakkit\Server\Storage\ObjectRef;
use Bakkit\Server\Storage\ReferenceDigest;
use Bakkit\Server\Storage\VersionRequest;
use PHPUnit\Framework\TestCase;

/**
 * The server's encoder against `fixtures/protocol/signed-messages-v1.json`,
 * which the Rust client wrote: the same inputs must give the same bytes, and
 * Sodium must accept the client's signatures over them. A04's "real Ed25519
 * verification in PHP Sodium" across the two implementations.
 */
final class SignedMessageFixtureTest extends TestCase
{
    /** @var array<string, mixed> */
    private array $fixture;
    /** @var array<string, array<string, string>> keys by role name */
    private array $keys;

    protected function setUp(): void
    {
        $this->fixture = json_decode(
            (string) file_get_contents(dirname(__DIR__, 3) . '/fixtures/protocol/signed-messages-v1.json'),
            true,
            flags: JSON_THROW_ON_ERROR,
        );
        $this->keys = array_column($this->fixture['keys'], null, 'role');
    }

    public function testKeyIdsAndPublicKeysMatch(): void
    {
        self::assertSame(['device', 'read', 'management'], array_keys($this->keys));
        foreach ($this->keys as $name => $key) {
            $role = self::role($name);
            $keyPair = sodium_crypto_sign_seed_keypair((string) hex2bin($key['seed']));
            self::assertSame($key['public_key'], bin2hex(sodium_crypto_sign_publickey($keyPair)), $name);
            self::assertSame($key['key_id'], bin2hex(SignedMessage::keyId($role, (string) hex2bin($key['public_key']))), $name);
        }
    }

    public function testTheClaimBytesAndSignaturesMatch(): void
    {
        $claim = $this->fixture['claim'];
        $message = SignedMessage::claim(
            $this->serverId(),
            (string) hex2bin($this->fixture['account_id']),
            $this->fixture['epoch'],
            (string) hex2bin($this->fixture['repository_id']),
            (string) hex2bin($claim['idempotency_id']),
            (string) hex2bin($this->keys['management']['public_key']),
            (string) hex2bin($this->keys['read']['public_key']),
            (string) hex2bin($this->keys['device']['public_key']),
            (string) hex2bin($claim['envelope']),
        );
        self::assertSame($claim['message'], bin2hex($message));
        foreach ($claim['signatures'] as $name => $signature) {
            $this->assertSignedBy($name, $message, $signature);
        }
    }

    public function testSessionBytesAndSignaturesMatch(): void
    {
        self::assertCount(3, $this->fixture['sessions']);
        foreach ($this->fixture['sessions'] as $session) {
            $scope = Scope::fromName($session['scope']);
            self::assertNotNull($scope);
            $message = SignedMessage::session($this->binding($session['role']), $scope);
            self::assertSame($session['message'], bin2hex($message), "{$session['role']} {$session['scope']}");
            $this->assertSignedBy($session['role'], $message, $session['signature']);
        }
    }

    public function testOperationBytesAndSignaturesMatch(): void
    {
        $expected = [
            'enroll_device' => Operation::EnrollDevice,
            'revoke_device' => Operation::RevokeDevice,
            'schedule_closure' => Operation::ScheduleClosure,
            'cancel_closure' => Operation::CancelClosure,
            'schedule_removal' => Operation::ScheduleRemoval,
            'recall_version' => Operation::RecallVersion,
            'release_hold' => Operation::ReleaseHold,
        ];
        self::assertSame(array_keys($expected), array_column($this->fixture['operations'], 'operation'));
        foreach ($this->fixture['operations'] as $entry) {
            $operation = $expected[$entry['operation']];
            $target = match ($operation) {
                Operation::EnrollDevice,
                Operation::RevokeDevice,
                Operation::ScheduleRemoval,
                Operation::RecallVersion,
                Operation::ReleaseHold => (string) hex2bin($entry['target']),
                Operation::ScheduleClosure => pack('N', $entry['target']),
                Operation::CancelClosure => '',
            };
            $message = SignedMessage::operation(
                $this->binding('management'),
                $operation,
                pack('J', $this->fixture['generation']) . $target,
            );
            self::assertSame($entry['message'], bin2hex($message), $entry['operation']);
            $this->assertSignedBy('management', $message, $entry['signature']);
        }
    }

    /** ADR 0009, section 2: the server's digest of each object from its declared references. */
    public function testReferenceDigestsMatch(): void
    {
        self::assertSame([1, 1, 3, 2], array_column($this->fixture['objects'], 'type'));
        $digests = [];
        foreach ($this->fixture['objects'] as $object) {
            $ref = ObjectRef::fromHex($object['type'], $object['id']);
            self::assertNotNull($ref);
            $children = [];
            foreach ($object['references'] as $reference) {
                $child = ObjectRef::fromHex($reference['type'], $reference['id']);
                self::assertNotNull($child);
                self::assertTrue($ref->mayReferTo($child));
                $children[] = [$child, $digests[$child->packed()]];
            }
            $digests[$ref->packed()] = ReferenceDigest::of($ref, $children);
            self::assertSame($object['digest'], bin2hex($digests[$ref->packed()]), "object {$object['id']}");
        }
        self::assertSame($this->fixture['objects'][0]['digest'], bin2hex(ReferenceDigest::ofLeaf(
            ObjectRef::fromHex(1, $this->fixture['objects'][0]['id']),
        )));
    }

    /** ADR 0009, section 6. */
    public function testCommitBytesAndSignatureMatch(): void
    {
        $commit = $this->fixture['commit'];
        self::assertSame(['content', 'tombstone'], array_column($commit['versions'], 'kind'));
        $versions = array_map(static fn (array $version): VersionRequest => new VersionRequest(
            (string) hex2bin($version['version_id']),
            (string) hex2bin($version['file_id']),
            (string) hex2bin($version['root_id']),
            $version['kind'] === 'content' ? VersionRequest::KIND_CONTENT : VersionRequest::KIND_TOMBSTONE,
            (string) hex2bin($version['manifest_id'] ?? str_repeat('00', 16)),
            (string) hex2bin($version['reference_digest'] ?? str_repeat('00', 32)),
        ), $commit['versions']);
        $message = SignedMessage::commit(
            $this->serverId(),
            (string) hex2bin($this->fixture['account_id']),
            (string) hex2bin($this->fixture['repository_id']),
            $this->fixture['epoch'],
            (string) hex2bin($this->keys['device']['key_id']),
            (string) hex2bin($commit['upload_id']),
            $versions,
        );
        self::assertSame($commit['message'], bin2hex($message));
        $this->assertSignedBy('device', $message, $commit['signature']);
        // The manifest's digest in the commit is the one the object list ends with.
        self::assertSame($this->fixture['objects'][3]['digest'], $commit['versions'][0]['reference_digest']);
    }

    public function testMalformedKeysAndSignaturesFailWithoutAnException(): void
    {
        $key = (string) hex2bin($this->keys['device']['public_key']);
        self::assertFalse(SignedMessage::verify('', 'message', $key));
        self::assertFalse(SignedMessage::verify(str_repeat("\0", 64), 'message', $key));
        self::assertFalse(SignedMessage::verify(str_repeat("\0", 64), 'message', 'short'));
        self::assertFalse(SignedMessage::verify(str_repeat("\0", 64), 'message', str_repeat("\0", 32)));
    }

    private function assertSignedBy(string $roleName, string $message, string $signatureHex): void
    {
        $key = $this->keys[$roleName];
        $signature = (string) hex2bin($signatureHex);
        self::assertTrue(SignedMessage::verify($signature, $message, (string) hex2bin($key['public_key'])), $roleName);
        self::assertFalse(SignedMessage::verify($signature, $message . "\0", (string) hex2bin($key['public_key'])));

        // Ed25519 is deterministic: Sodium signing with the same seed gives the client's signature.
        $keyPair = sodium_crypto_sign_seed_keypair((string) hex2bin($key['seed']));
        self::assertSame($signatureHex, bin2hex(sodium_crypto_sign_detached($message, sodium_crypto_sign_secretkey($keyPair))));
    }

    private function binding(string $roleName): ChallengeBinding
    {
        $challenge = $this->fixture['challenge'];
        return new ChallengeBinding(
            $this->serverId(),
            (string) hex2bin($this->fixture['account_id']),
            (string) hex2bin($this->fixture['repository_id']),
            $this->fixture['epoch'],
            (string) hex2bin($this->keys[$roleName]['key_id']),
            (string) hex2bin($challenge['challenge_id']),
            (string) hex2bin($challenge['nonce']),
            $challenge['expires_at'],
        );
    }

    private function serverId(): string
    {
        return (string) hex2bin(substr($this->fixture['server_id'], 4));
    }

    private static function role(string $name): Role
    {
        return match ($name) {
            'device' => Role::Device,
            'read' => Role::Read,
            'management' => Role::Management,
        };
    }
}
