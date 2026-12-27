import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { renderNotices, shippedNpmEntries, validateRustSource, vendorDigest } from './third-party-notices.mjs';

test('include the shipped CSS reset and preload helper, excluding tooling and nested copies', () => {
  const packages = {
    '': {},
    'node_modules/tailwindcss': { dev: true },
    'node_modules/vite': { dev: true },
    'node_modules/react': {},
    'node_modules/vitest': { dev: true },
    'node_modules/vitest/node_modules/vite': { dev: true },
  };
  assert.deepEqual(shippedNpmEntries(packages).map(([name]) => name),
    ['node_modules/tailwindcss', 'node_modules/vite', 'node_modules/react']);
  delete packages['node_modules/vite'];
  assert.throws(() => shippedNpmEntries(packages), /missing client dependency/);
});

function fixture(t, name) {
  const output = path.resolve('src-tauri/target/notices-review');
  mkdirSync(output, { recursive: true });
  const dir = mkdtempSync(path.join(output, 'notice-test-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return { name, dir, id: 'npm ' + name + '@1.0.0', version: '1.0.0', license: 'MIT' };
}

test('only the reviewed single-instance source is accepted outside crates.io', (t) => {
  const plugin = { name: 'tauri-plugin-single-instance', version: '2.4.3', source: null,
    manifest_path: path.resolve('src-tauri/vendor/tauri-plugin-single-instance/Cargo.toml') };
  validateRustSource(plugin);
  for (const change of [{ name: 'other' }, { version: '2.4.4' }, { source: 'git+file:///local' },
    { manifest_path: path.resolve('src-tauri/Cargo.toml') }]) {
    assert.throws(() => validateRustSource({ ...plugin, ...change }), /non-registry/);
  }
  const { dir } = fixture(t, 'vendor');
  writeFileSync(path.join(dir, 'file'), 'original');
  const initial = vendorDigest(dir);
  writeFileSync(path.join(dir, 'file'), 'changed');
  assert.notEqual(vendorDigest(dir), initial);
  writeFileSync(path.join(dir, 'file'), 'original');
  writeFileSync(path.join(dir, 'extra'), 'original');
  assert.notEqual(vendorDigest(dir), initial);
});

test('notices are deterministic, deduplicate shared terms and preserve individual credits', (t) => {
  const first = fixture(t, 'first');
  const second = fixture(t, 'second');
  writeFileSync(path.join(first.dir, 'LICENSE'), 'Shared license\r\nterms\r\n');
  writeFileSync(path.join(second.dir, 'LICENSE.txt'), 'Shared license\nterms\n');
  writeFileSync(path.join(first.dir, 'COPYRIGHT'), 'Copyright 2026 First contributor');
  writeFileSync(path.join(second.dir, 'NOTICE'), 'Copyright 2026 Second contributor');
  writeFileSync(path.join(second.dir, 'unrelated.txt'), 'excluded content');
  const result = renderNotices([second, first], '1.2.3');
  assert.deepEqual(result, renderNotices([first, second], '1.2.3'));
  assert.equal(result.coverage.uniqueTexts, 3);
  assert.equal(result.coverage.sha256, createHash('sha256').update(result.text).digest('hex'));
  assert.equal(result.text.split('Shared license').length, 2);
  assert.match(result.text, /First contributor/);
  assert.match(result.text, /Second contributor/);
  assert.doesNotMatch(result.text, /excluded content/);
  assert.ok(!JSON.stringify(result).includes(first.dir));
});

test('missing terms, local paths and changed supplemental revisions stop generation', (t) => {
  const pkg = fixture(t, 'example');
  assert.throws(() => renderNotices([pkg], '1.0.0'), /Missing license/);
  writeFileSync(path.join(pkg.dir, 'LICENSE'), 'file:///private/example');
  assert.throws(() => renderNotices([pkg], '1.0.0'), /filesystem path/);
  const crate = { ...pkg, name: 'webview2-com', id: 'cargo webview2-com@0.0.1' };
  writeFileSync(path.join(pkg.dir, '.cargo_vcs_info.json'), JSON.stringify({ git: { sha1: '0'.repeat(40) } }));
  assert.throws(() => renderNotices([crate], '1.0.0'), /upstream notice/);
});
