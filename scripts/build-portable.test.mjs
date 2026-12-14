import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { packagePortable } from './build-portable.mjs';

function fixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), 'calltrix portable-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const release = path.join(root, 'src-tauri/target/x86_64-pc-windows-msvc/release');
  mkdirSync(path.join(release, 'data'), { recursive: true });
  mkdirSync(path.join(root, 'scripts'));
  writeFileSync(path.join(root, 'LICENSE'), 'license');
  writeFileSync(path.join(root, 'THIRD_PARTY_NOTICES.txt'), 'notices');
  writeFileSync(path.join(root, 'scripts/portable-readme.txt'), 'instructions');
  return { root, release };
}

test('portable config keeps the installed identity and NSIS target separate', () => {
  const config = (file) => JSON.parse(readFileSync(new URL('../src-tauri/' + file, import.meta.url)));
  const installed = config('tauri.conf.json');
  assert.equal(installed.identifier, 'com.calltrix.app');
  assert.ok(installed.bundle.targets.includes('nsis'));
  assert.deepEqual(config('tauri.portable.conf.json'), {
    identifier: 'com.calltrix.app.portable',
    bundle: { active: false },
  });
});

test('portable packaging rejects malformed versions and non-file binaries', (t) => {
  const { root, release } = fixture(t);
  assert.throws(() => packagePortable(root, '../0.1.0'), /version/);
  mkdirSync(path.join(release, 'calltrix.exe'));
  assert.throws(() => packagePortable(root, '0.1.0'), /regular file/);
  assert.deepEqual(readdirSync(path.join(root, 'src-tauri/target/portable')), []);
});

test('Windows ZIP contains only the portable executable, instructions and license', {
  skip: process.platform !== 'win32',
}, (t) => {
  const { root, release } = fixture(t);
  const installed = path.join(root, 'src-tauri/target/release');
  mkdirSync(installed);
  writeFileSync(path.join(installed, 'calltrix.exe'), 'installed');
  writeFileSync(path.join(release, 'calltrix.exe'), 'portable');
  writeFileSync(path.join(release, 'data/calltrix.db'), 'synthetic');
  writeFileSync(path.join(release, 'example.log'), 'synthetic');
  const archive = packagePortable(root, '0.1.0');
  const tar = path.join(process.env.SystemRoot, 'System32/tar.exe');
  const list = execFileSync(tar, ['-tf', archive], { encoding: 'utf8' });
  assert.deepEqual(list.trim().split(/\r?\n/).sort(), [
    'Calltrix-Portable/Calltrix.exe', 'Calltrix-Portable/LICENSE', 'Calltrix-Portable/README.txt',
    'Calltrix-Portable/THIRD_PARTY_NOTICES.txt',
  ]);
  const readExe = () => execFileSync(tar, ['-xOf', archive, 'Calltrix-Portable/Calltrix.exe'], { encoding: 'utf8' });
  assert.equal(readExe(), 'portable');
  writeFileSync(path.join(release, 'calltrix.exe'), 'updated');
  assert.equal(packagePortable(root, '0.1.0'), archive);
  assert.equal(readExe(), 'updated');
  assert.equal(readFileSync(path.join(installed, 'calltrix.exe'), 'utf8'), 'installed');
});
