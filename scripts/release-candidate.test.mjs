import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { assertSnapshotSource, assertVersions, snapshotPaths, versionEntries } from './release-candidate.mjs';

test('all six app version fields agree', () => {
  const entries = versionEntries(fileURLToPath(new URL('../', import.meta.url)));
  assert.equal(assertVersions(entries), entries.package);
  assert.throws(() => assertVersions({ ...entries, cargoLock: '999.0.0' }), /mismatch/);
  assert.throws(() => assertVersions({ ...entries, tauri: undefined }), /mismatch/);
});

test('snapshot includes new source files and deduplicates deterministically', () => {
  assert.deepEqual(snapshotPaths(['src/new.ts', 'src/main.ts', 'src/new.ts']), ['src/main.ts', 'src/new.ts']);
  assert.deepEqual(snapshotPaths(['.env.example']), ['.env.example']);
});

test('snapshot refuses private configuration, credentials and path escape', () => {
  for (const file of ['.env.local', 'src/.env.production', 'cert.pfx', 'private.KEY', '../escape', '/outside', '.git/config', 'src\\file', 'C:/outside', '.aws/credentials', '.ssh/config', '.npmrc', '.codex/auth.json', 'calltrix.db', 'capture.pcap', 'runtime.log']) {
    assert.throws(() => snapshotPaths([file]));
  }
});

test('snapshot exclusions cover Windows case aliases and rotated logs', () => {
  for (const file of ['.ENV', '.env.LOCAL', '.SSH/id_ed25519', '.AWS/config', '.Git/config', 'runtime.log.2026-11-27', 'error.LOG.1', 'runtime.log-old']) {
    assert.throws(() => snapshotPaths([file]));
  }
});

test('snapshot excludes tracked deletions but still inspects new files', () => {
  assert.deepEqual(snapshotPaths(['src/old.ts', 'src/new.ts'], ['src/old.ts']), ['src/new.ts']);
  assert.throws(() => snapshotPaths(['src/old.ts', 'new.pfx'], ['src/old.ts']));
});

test('snapshot rejects profile exports, database sidecars, recordings and build artifacts', () => {
  for (const file of ['test.db-wal', 'DATA.sqlite3-shm', 'data.sqlite-journal', 'accounts.json', 'Contacts.csv',
    'call-history-1.csv', 'portable.id', 'recording.wav', 'trace.har', 'core.dmp', 'client.pdb', 'setup.EXE',
    'internal.ZIP', 'private.jks', 'private.keystore', '.netrc']) {
    assert.throws(() => snapshotPaths([file]));
  }
});

test('release snapshot requires a clean source unless dirty content is explicitly requested', () => {
  assert.doesNotThrow(() => assertSnapshotSource(''));
  assert.throws(() => assertSnapshotSource('?? innocent-name.txt\n'), /Source tree is dirty/);
  assert.throws(() => assertSnapshotSource(' M src/main.ts\n'), /Source tree is dirty/);
  assert.doesNotThrow(() => assertSnapshotSource('?? innocent-name.txt\n', true));
});
