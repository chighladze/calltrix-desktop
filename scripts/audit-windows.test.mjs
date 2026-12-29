import assert from 'node:assert/strict';
import test from 'node:test';
import { verifyAudit } from './audit-windows.mjs';
import { cargoTreeArgs } from './cargo-tree.mjs';

const tree = 'calltrix v0.1.1 (example)|default\ntauri v2.13.1|\nrusqlite v0.41.1|\nwindows-sys v0.59.0|\ntauri-build v2.8.1|';
const scope = { version: '0.1.1', channel: 'alpha', target: 'x86_64-pc-windows-msvc' };
const lock = '[[package]]\nname = "calltrix"\nversion = "0.1.1"\n' +
  '[[package]]\nname = "tauri"\nversion = "2.13.1"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n';
const candidate = {
  database: { 'advisory-count': 1 }, lockfile: { 'dependency-count': 2 },
  settings: { severity: null, ignore: [], target_os: [], target_arch: [],
    informational_warnings: ['notice', 'unsound', 'unmaintained'] },
  vulnerabilities: { found: false, count: 0, list: [] },
};
function warning(id, name, version, kind = 'unmaintained') {
  return { ...candidate, warnings: { [kind]: [{ kind, advisory: { id, package: name, informational: kind },
    package: { name, version, source: 'registry+https://github.com/rust-lang/crates.io-index' } }] } };
}
const check = (data, build = tree, runtime = tree) => verifyAudit(data, scope, build, runtime, lock);
const chrono = warning('RUSTSEC-2026-0543', 'chrono', '0.4.43');
const clean = { ...candidate, warnings: {} };

test('Cargo tree disables forced CI colors and preserves plain repeated dependencies', () => {
  const flags = ['--locked', '--target', scope.target, '--format', '{p}|{f}'];
  assert.deepEqual(cargoTreeArgs(...flags), ['tree', '--color', 'never', ...flags]);
  assert.doesNotThrow(() => check(clean, tree + '\nwindows-sys v0.59.0|std (*)'));
  assert.throws(() => check(clean, tree + '\nwindows-sys v0.59.0|std \x1b[33m(*)\x1b[39m'), /format/);
});

test('refuse regressions to the pre-upgrade tao and unmaintained Unicode packages', () => {
  for (const issue of [
    warning('RUSTSEC-2026-0717', 'tao', '0.34.5', 'unsound'),
    warning('RUSTSEC-2025-0081', 'unic-char-property', '0.9.0'),
    warning('RUSTSEC-2025-0075', 'unic-char-range', '0.9.0'),
    warning('RUSTSEC-2025-0080', 'unic-common', '0.9.0'),
    warning('RUSTSEC-2025-0100', 'unic-ucd-ident', '0.9.0'),
    warning('RUSTSEC-2025-0098', 'unic-ucd-version', '0.9.0'),
    warning('RUSTSEC-2026-0371', 'zbus_names', '4.3.1'),
    warning('RUSTSEC-2026-0370', 'zvariant', '5.9.2'),
    warning('RUSTSEC-2026-0372', 'zvariant_derive', '5.9.2'),
  ]) assert.throws(() => check(issue), /Unreviewed/);
});

test('reject former exceptions even when absent from the Windows build and runtime', () => {
  assert.doesNotThrow(() => check(clean));
  for (const pkg of ['chrono', 'zbus', 'zbus_names', 'zvariant', 'zvariant_derive']) {
    const contaminated = tree + '\n' + pkg + ' v1.2.3|';
    assert.throws(() => check(clean, contaminated), /Excluded/);
    assert.throws(() => check(clean, tree, contaminated), /Excluded/);
  }
  for (const issue of [
    chrono,
    warning('RUSTSEC-2024-0370', 'proc-macro-error', '1.0.4'),
    warning('RUSTSEC-2025-0057', 'fxhash', '0.2.1'),
    warning('RUSTSEC-2026-0543', 'chrono', '0.4.44'),
    warning('RUSTSEC-2026-0543', 'other', '0.4.43'),
    warning('RUSTSEC-2026-0543', 'chrono', '0.4.43', 'unsound'),
    warning('RUSTSEC-2099-0001', 'chrono', '0.4.43'),
  ]) assert.throws(() => check(issue), /Unreviewed/);
  const oldLock = lock.replace('"tauri"', '"chrono"').replace('2.13.1', '0.4.43');
  for (const invalid of [oldLock, oldLock.replace('0.4.43', '0.4.44'), oldLock.replace('github.com', 'example.org')]) {
    assert.throws(() => verifyAudit(clean, scope, tree, tree, invalid), /Unreviewed/);
  }
});

test('scope the Windows dependency checks to the reviewed release and platform', () => {
  for (const other of [{ version: '0.1.0' }, { version: '0.1.2' }, { channel: 'stable' }, { channel: undefined },
    { target: 'x86_64-unknown-linux-gnu' }, { target: 'aarch64-pc-windows-msvc' }]) {
    assert.throws(() => verifyAudit(clean, { ...scope, ...other }, tree, tree, lock), /requires Windows/);
  }
  assert.throws(() => check(clean, tree.split('\n').slice(0, 2).join('\n')), /Incomplete/);
  assert.throws(() => check(clean, tree + '\nglib v0.18.5|'), /Excluded/);
  assert.throws(() => check(clean, tree, tree + '\nrand v0.7.3|std'), /legacy rand/);
  assert.throws(() => check(clean, tree + '\nrand v0.7.3|std,log'), /legacy rand/);
});

test('reject vulnerabilities, filtered or incomplete reports and invalid graphs', () => {
  assert.throws(() => check({ ...chrono, vulnerabilities: { found: true, count: 1, list: [{}] } }), /vulnerability/);
  assert.throws(() => check({ ...chrono, settings: { ...candidate.settings, ignore: ['RUSTSEC-2026-0543'] } }), /filtered/);
  assert.throws(() => check({ ...chrono, warnings: undefined }), /Incomplete/);
  assert.throws(() => check({ ...chrono, lockfile: { 'dependency-count': 1 } }), /Incomplete/);
  assert.throws(() => check(chrono, ''), /Incomplete/);
  assert.throws(() => check(chrono, tree + '\nunknown'), /format/);
});

test('refuse legacy rand in either graph and glib warnings even outside Windows', () => {
  const rand = warning('RUSTSEC-2026-0097', 'rand', '0.7.3', 'unsound');
  const build = tree + '\nrand v0.7.3|alloc,std';
  assert.throws(() => check(clean, build), /legacy rand/);
  assert.throws(() => check(rand), /Unreviewed/);
  assert.throws(() => check(rand, build + ',log (*)'), /Unreviewed/);
  assert.throws(() => check(rand, build, build), /Unreviewed/);
  assert.throws(() => check(warning('RUSTSEC-2026-0097', 'rand', '0.8.5', 'unsound')), /Unreviewed/);
  const glib = warning('RUSTSEC-2024-0429', 'glib', '0.18.5', 'unsound');
  assert.throws(() => check(glib), /Unreviewed/);
  assert.throws(() => check(glib, tree + '\nglib v0.18.5|'), /Excluded/);
});

test('never accept a yanked package without an advisory or an alternative registry', () => {
  const report = { ...chrono, warnings: { yanked: [{ kind: 'yanked', package: { name: 'pin-project-lite', version: '0.2.16' }, advisory: null }] } };
  assert.throws(() => check(report), /Unreviewed/);
  const other = structuredClone(chrono);
  other.warnings.unmaintained[0].package.source = 'git+file:///local/review';
  assert.throws(() => check(other), /Unreviewed/);
});
