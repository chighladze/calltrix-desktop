import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { packagePortable } from './build-portable.mjs';
import { checkCleanBuild, packagePaths, stageWindowsPackages } from './windows-packages.mjs';

const version = '1.2.3';
const windows = { skip: process.platform !== 'win32' };

function fakePe(machine) {
  const bytes = Buffer.alloc(128);
  bytes.write('MZ');
  bytes.writeUInt32LE(64, 60);
  bytes.write('PE', 64);
  bytes.writeUInt16LE(machine, 68);
  return bytes;
}

function fixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), 'calltrix windows-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const paths = packagePaths(root, version);
  checkCleanBuild(paths);
  mkdirSync(path.dirname(paths.installer), { recursive: true });
  mkdirSync(path.dirname(paths.executable), { recursive: true });
  mkdirSync(path.join(root, 'scripts'));
  writeFileSync(path.join(root, 'scripts/portable-readme.txt'), 'instructions');
  writeFileSync(path.join(root, 'LICENSE'), 'license');
  writeFileSync(path.join(root, 'THIRD_PARTY_NOTICES.txt'), 'notices');
  writeFileSync(paths.installer, fakePe(0x14c));
  writeFileSync(paths.executable, fakePe(0x8664));
  return { root, paths };
}

test('only canonical versions and matching tags are accepted', () => {
  for (const invalid of ['v1.2.3', '01.2.3', '1.2.03', '1.2.3-alpha', '../1.2.3']) {
    assert.throws(() => packagePaths('.', invalid), /canonical/);
  }
  for (const tag of ['v1.2.4', 'v1.2.3-rc', '1.2.3', 'v1.2.3/extra']) {
    assert.throws(() => packagePaths('.', version, 'refs/tags/' + tag), /must match/);
  }
  for (const ref of ['refs/tags/v0.1.0', 'refs/heads/DEV', 'refs/heads/main', '']) {
    assert.doesNotThrow(() => packagePaths('.', '0.1.0', ref));
  }
});

test('signing uses fresh, separate paths for each application', (t) => {
  const root = mkdtempSync(path.join(tmpdir(), 'calltrix sign-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const paths = packagePaths(root, version);
  const cargo = path.join(root, 'src-tauri/target');
  assert.equal(path.relative(cargo, paths.installedApp), path.join('release', 'calltrix.exe'));
  assert.equal(path.relative(cargo, paths.executable), path.join('x86_64-pc-windows-msvc', 'release', 'calltrix.exe'));
  mkdirSync(paths.signingInputs, { recursive: true });
  assert.throws(() => checkCleanBuild(paths), /clean checkout/);
});

test('unsigned executables cannot produce a signed manifest or ZIP', windows, (t) => {
  const { root, paths } = fixture(t);
  writeFileSync(path.join(root, 'package.json'), JSON.stringify({ version }));
  writeFileSync(paths.installedApp, fakePe(0x8664));
  const moduleUrl = new URL('./windows-packages.mjs', import.meta.url).href;
  const result = spawnSync(process.execPath, ['--input-type=module', '-e',
    `import { stageWindowsPackages } from ${JSON.stringify(moduleUrl)};
     stageWindowsPackages(process.cwd(), '${version}', 'refs/heads/main', 'signpath');`], {
    cwd: root, encoding: 'utf8', env: { ...process.env, SIGNPATH_CERT_SHA256: 'a'.repeat(64) },
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /embedded Authenticode/);
  assert.equal(existsSync(paths.output), false);
  assert.equal(existsSync(paths.portable), false);
  assert.throws(() => stageWindowsPackages(root, version, '', true), /packaging mode/);
});

test('CI preflight rejects old outputs and staging rejects missing or invalid files', (t) => {
  const { root, paths } = fixture(t);
  assert.throws(() => checkCleanBuild(paths), /clean checkout/);
  assert.throws(() => stageWindowsPackages(root, version), /ENOENT/);
  mkdirSync(path.dirname(paths.portable));
  writeFileSync(paths.portable, '');
  assert.throws(() => stageWindowsPackages(root, version), /Empty/);
  writeFileSync(paths.portable, 'invalid archive');
  assert.throws(() => stageWindowsPackages(root, version), /ZIP/);
  writeFileSync(paths.installer, 'invalid installer');
  assert.throws(() => stageWindowsPackages(root, version), /executable/);
  assert.equal(existsSync(paths.output), false);
});

test('staging rejects extra ZIP entries, stale binaries and wrong CPU', windows, (t) => {
  const { root, paths } = fixture(t);
  mkdirSync(path.dirname(paths.portable));
  execFileSync(path.join(process.env.SystemRoot, 'System32/tar.exe'), ['-a', '-cf', paths.portable, 'LICENSE'], { cwd: root });
  assert.throws(() => stageWindowsPackages(root, version), /archive entries/);
  packagePortable(root, version);
  const changed = fakePe(0x8664);
  changed[127] = 1;
  writeFileSync(paths.executable, changed);
  assert.throws(() => stageWindowsPackages(root, version), /does not match/);
  writeFileSync(paths.executable, fakePe(0x14c));
  packagePortable(root, version);
  assert.throws(() => stageWindowsPackages(root, version), /architecture/);
  assert.equal(existsSync(paths.output), false);
});

test('staging includes exactly both packages, checksums and the website manifest', windows, (t) => {
  const { root, paths } = fixture(t);
  packagePortable(root, version);
  writeFileSync(path.join(path.dirname(paths.portable), 'unrelated.log'), 'synthetic');
  const output = stageWindowsPackages(root, version, 'refs/tags/v1.2.3');
  const entry = (fileName, source) => {
    const bytes = readFileSync(path.join(output, fileName));
    assert.deepEqual(bytes, readFileSync(source));
    return { fileName, bytes: bytes.length, sha256: createHash('sha256').update(bytes).digest('hex') };
  };
  const installer = entry('Calltrix-1.2.3-x64-Setup.exe', paths.installer);
  const portable = entry('Calltrix-1.2.3-x64-Portable.zip', paths.portable);
  assert.deepEqual(readdirSync(output).sort(), [installer.fileName, portable.fileName, 'SHA256SUMS.txt', 'windows-release.json'].sort());
  assert.deepEqual(JSON.parse(readFileSync(path.join(output, 'windows-release.json'))), {
    schemaVersion: 1, version, target: 'x86_64-pc-windows-msvc', signed: false, installer, portable,
  });
  assert.equal(readFileSync(path.join(output, 'SHA256SUMS.txt'), 'utf8'),
    `${installer.sha256}  ${installer.fileName}\n${portable.sha256}  ${portable.fileName}\n`);
  assert.throws(() => stageWindowsPackages(root, version), /previous/);
});
