// Offline inventory of the Windows application. Run from the checkout being built.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { cargoTreeArgs } from './cargo-tree.mjs';

const target = 'x86_64-pc-windows-msvc';
const supplements = fileURLToPath(new URL('notices/', import.meta.url));
const sha256 = data => createHash('sha256').update(data).digest('hex');
const json = file => JSON.parse(readFileSync(file, 'utf8'));
const noticeName = /^(?:unlicense|licen[cs]es?|copying|copyright|notices?|third[-_]?party[-_]?notices?)(?:[._-].*)?$/i;

function readText(dir, name) {
  const file = path.join(dir, name);
  if (!lstatSync(file).isFile() || !realpathSync(file).startsWith(realpathSync(dir) + path.sep)) {
    throw new Error('Refusing a notice outside its package.');
  }
  const text = new TextDecoder('utf8', { fatal: true }).decode(readFileSync(file)).replace(/\r\n?/g, '\n').trim();
  if (!text || text.includes('\0')) throw new Error('Expected a nonempty text notice.');
  return text;
}

// The emitted CSS includes Tailwind Preflight and Vite injects the preload helper.
// Both parts ship in the WebView even though their generators are dev dependencies.
const bundledTools = new Set(['node_modules/tailwindcss', 'node_modules/vite']);

export function shippedNpmEntries(packages) {
  for (const location of bundledTools) {
    if (!Object.hasOwn(packages, location)) throw new Error('Review the missing client dependency ' + location);
  }
  return Object.entries(packages).filter(([location, entry]) =>
    location && (!entry.dev || bundledTools.has(location)));
}

function npmPackages() {
  const result = [];
  for (const [location, entry] of shippedNpmEntries(json('package-lock.json').packages)) {
    const name = location.split('node_modules/').at(-1);
    if (entry.devOptional && (name.startsWith('@types/') || name === 'csstype')) continue;
    if (!/^https:\/\/registry\.npmjs\.org\//.test(entry.resolved) || location.includes('..') ||
        !location.startsWith('node_modules/') || realpathSync(location) !== path.resolve(location)) {
      throw new Error('Expected a regular, locally installed npm registry package.');
    }
    const installed = json(path.join(location, 'package.json'));
    if (installed.name !== name || installed.version !== entry.version || installed.license !== entry.license) {
      throw new Error('Installed npm metadata differs from the lockfile. Run npm ci first.');
    }
    result.push({ id: 'npm ' + name + '@' + entry.version, name, version: entry.version,
      license: entry.license, dir: location });
  }
  return result;
}

const instanceDir = fileURLToPath(new URL('../src-tauri/vendor/tauri-plugin-single-instance', import.meta.url));
const instanceId = 'tauri-plugin-single-instance v2.4.3';

// Path crates have no registry checksum in Cargo.lock. Pin the reviewed source,
// metadata and licenses as one tree, including the Linux D-Bus compatibility patch.
export function vendorDigest(dir) {
  const entries = readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter(entry => !entry.isDirectory()).map(entry => {
      if (!entry.isFile()) throw new Error('Unexpected link in vendored plugin.');
      const file = path.join(entry.parentPath, entry.name);
      return [path.relative(dir, file).split(path.sep).join('/'), sha256(readFileSync(file))];
    }).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  return sha256(JSON.stringify(entries));
}

export function validateRustSource({ name, version, source, manifest_path }) {
  if (source === 'registry+https://github.com/rust-lang/crates.io-index') return;
  const expected = path.join(instanceDir, 'Cargo.toml');
  if (source !== null || name + ' v' + version !== instanceId ||
      manifest_path !== expected || realpathSync(expected) !== expected ||
      vendorDigest(instanceDir) !== '56073a0ac49b494e570b4285f46c54685c1966ff9d136c1af62599bbaea3da7a') {
    throw new Error('Review the non-registry Rust source before generating public notices.');
  }
}

function rustPackages() {
  const cargo = (...args) => execFileSync('cargo', [...args, '--manifest-path', 'src-tauri/Cargo.toml',
    '--locked', '--offline'], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  const tree = cargo(...cargoTreeArgs('--target', target, '--edges', 'normal,no-proc-macro',
    '--prefix', 'none', '--format', '{p}'));
  const runtime = new Set(tree.trim().split(/\r?\n/).slice(1).map(line => line.replace(/ \(\*\)$/, '')));
  const { packages } = JSON.parse(cargo('metadata', '--filter-platform', target, '--format-version', '1'));
  const result = [];
  for (const { name, version, license, source, manifest_path } of packages) {
    const id = name + ' v' + version;
    const key = source === null ? id + ' (' + path.dirname(manifest_path) + ')' : id;
    if (!runtime.delete(key)) continue;
    validateRustSource({ name, version, source, manifest_path });
    result.push({ id: 'cargo ' + name + '@' + version, name, version, license, dir: path.dirname(manifest_path) });
  }
  if (runtime.size || !result.length) throw new Error('Unmatched packages in the Windows Cargo dependency tree.');
  return result;
}

// Some published crates omit workspace-level notices. Each file carries the original revision URLs.
function supplement(pkg, cargo, add) {
  const { name, version, dir } = pkg;
  const file = (source, name) => add(name, readText(source, name));
  const upstream = filename => {
    const text = readText(supplements, filename);
    const revision = json(path.join(dir, '.cargo_vcs_info.json')).git.sha1;
    if (!/^[a-f0-9]{40}$/.test(revision) || !text.includes('/blob/' + revision + '/')) {
      throw new Error('Review the upstream notice for ' + pkg.id);
    }
    add('Upstream ' + filename, text);
  };
  // These distributions refer to standard terms in short headers or accompanying notices.
  const terms = fileName => readText(cargo.find(p => p.name === 'anyhow').dir, fileName);
  if (name === 'siphasher' || name === 'lucide-react') add('MIT terms', terms('LICENSE-MIT'));
  if (name.startsWith('unic-') || ['siphasher', 'dasp_sample', 'tagptr'].includes(name)) {
    add('Apache 2.0 terms', terms('LICENSE-APACHE'));
  }
  if (pkg.id.startsWith('npm ')) {
    if (name === '@tauri-apps/plugin-dialog' || name === '@tauri-apps/plugin-notification') {
      const companion = cargo.find(p => p.name === name.replace('@tauri-apps/', 'tauri-') && p.version === version);
      if (!companion) throw new Error('Review Tauri plugin notices for ' + pkg.id);
      file(companion.dir, 'LICENSE_APACHE-2.0');
      file(companion.dir, 'LICENSE_MIT');
    }
    return;
  }

  if (existsSync(path.join(dir, 'src/lib.rs'))) {
    const header = readText(dir, 'src/lib.rs').match(/^\/\/ Copyright.*\n(?:\/\/(?![!/]).*\n)*/)?.[0];
    if (header) add('Source notice', header.replace(/^\/\/ ?/gm, '').trim());
  }
  if (name === 'dasp_sample') upstream('rust-audio.txt');
  if (name.startsWith('unic-')) upstream('unic.txt');
  if (name === 'webview2-com' || name === 'webview2-com-sys') upstream('webview2-rs.txt');
  if (name === 'webview2-com-sys') {
    const loader = readFileSync(path.join(dir, 'x64/WebView2LoaderStatic.lib'));
    if (sha256(loader) !== '89c6b872783b8f6c3cedbff618adb42082d455c615453ae10cfc753f1e8f25d8') {
      throw new Error('Review the Microsoft WebView2 SDK notices for the new loader.');
    }
    add('Microsoft WebView2 SDK', readText(supplements, 'webview2-sdk.txt'));
  }
  if (name === 'alloc-stdlib' || name === 'brotli') upstream('dropbox-bsd.txt');
  if (name === 'brotli-decompressor') file(cargo.find(p => p.name === 'brotli').dir, 'LICENSE.MIT');
  if (name === 'brotli' || name === 'brotli-decompressor') {
    const source = name === 'brotli' ? 'src/enc/entropy_encode.rs' : 'src/context.rs';
    const notice = readText(dir, source).match(/Copyright \d{4} Google Inc\. All Rights Reserved\./)?.[0];
    if (!notice) throw new Error('Review Brotli source notices.');
    add(source, notice);
  }
  if (name === 'regex-syntax') file(dir, 'src/unicode_tables/LICENSE-UNICODE');
  if (name === 'tracing-core') file(dir, 'src/spin/LICENSE');
  if (name === 'libsqlite3-sys') {
    const source = readText(dir, 'sqlite3/sqlite3.c');
    const sqlite = source.match(/from SQLite\n\*\* version ([0-9.]+)\./)?.[1];
    const notice = source.match(/\*\* The author disclaims copyright[\s\S]+?never taking more than you give\./)?.[0];
    if (!sqlite || !notice) throw new Error('Review bundled SQLite notices.');
    add('SQLite ' + sqlite, notice.replace(/^\*\* ?/gm, ''));
  }
}

export function renderNotices(packages, version) {
  const texts = new Map();
  const inventory = [];
  const references = [];
  for (const pkg of packages.toSorted((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0)) {
    const files = {};
    const add = (name, text) => {
      const key = text.replace(/\s+/g, ' ');
      if (!texts.has(key)) texts.set(key, { id: 'N' + String(texts.size + 1).padStart(3, '0'), text });
      files[name] = texts.get(key).id;
    };
    for (const filename of readdirSync(pkg.dir).filter(name => noticeName.test(name)).sort()) {
      add(filename, readText(pkg.dir, filename));
    }
    supplement(pkg, packages, add);
    if (!pkg.license || !Object.keys(files).some(name => name !== 'Source notice')) {
      throw new Error('Missing license for ' + pkg.id);
    }
    const source = pkg.dir === instanceDir
      ? 'Calltrix source: src-tauri/vendor/tauri-plugin-single-instance (Linux D-Bus patch)'
      : pkg.id.startsWith('cargo ')
      ? 'https://crates.io/api/v1/crates/' + pkg.name + '/' + pkg.version + '/download'
      : 'https://www.npmjs.com/package/' + pkg.name + '/v/' + pkg.version;
    const entries = Object.entries(files).map(([name, ref]) => name + ' [' + ref + ']');
    inventory.push([pkg.id + '  |  ' + pkg.license, '  ' + source, '  ' + entries.join(', ')].join('\n'));
    references.push({ id: pkg.id, license: pkg.license, files });
  }
  const sections = Array.from(texts.values(), ({ id, text }) => '[' + id + ']\n' + text);
  const text = [
    'Calltrix ' + version + '  |  Third-party notices for Windows x64',
    'Application dependencies\n========================',
    'The inventory covers the npm runtime packages and the normal Windows Rust dependency tree.\n' +
    'The license expressions are from package metadata. Bracketed numbers identify the texts below.\n' +
    'The option-ext entry links to its MPL-2.0 source distribution.',
    ...inventory, 'Installer components\n====================',
    readText(supplements, 'nsis.txt'), readText(supplements, 'nsis-tauri-utils.txt'),
    'License and attribution texts\n=============================', ...sections,
  ].join('\n\n') + '\n';
  if (/(?:\b[A-Za-z]:[\\/]|file:\/\/|\/(?:home|Users|tmp)\/)/i.test(text)) {
    throw new Error('Unexpected filesystem path in public notices.');
  }
  return { text, coverage: { version, target, sha256: sha256(text), uniqueTexts: texts.size, packages: references } };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  // The pinned CLI embeds the download URLs and digests for this NSIS distribution and plug-in.
  if (json('node_modules/@tauri-apps/cli/package.json').version !== '2.10.0') {
    throw new Error('Check NSIS and nsis_tauri_utils versions before updating installer notices.');
  }
  const npm = npmPackages();
  const cargo = rustPackages();
  const { text, coverage } = renderNotices([...npm, ...cargo], json('package.json').version);
  const output = 'src-tauri/target/notices-review';
  mkdirSync(output, { recursive: true });
  if (realpathSync(output) !== path.resolve(output)) throw new Error('Unsafe notices output directory.');
  writeFileSync(path.join(output, 'THIRD_PARTY_NOTICES.txt'), text);
  writeFileSync(path.join(output, 'coverage.json'), JSON.stringify(coverage, null, 2) + '\n');
  console.log('Generated notices for %d npm and %d Cargo packages. SHA-256 %s', npm.length, cargo.length, coverage.sha256);
}
