// Check the full lockfile without RustSec exceptions or target filters.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { cargoTreeArgs } from './cargo-tree.mjs';
import { assertVersions, versionEntries } from './release-candidate.mjs';

const windows = 'x86_64-pc-windows-msvc';

export function verifyAudit(report, scope, build, runtime, lock) {
  const { version, channel, target } = scope;
  if (version !== '0.1.1' || channel !== 'alpha' || target !== windows) {
    throw Error('This audit requires Windows x64 0.1.1 alpha');
  }
  const packages = lock.split(/^\[\[package\]\]\r?\n/m).slice(1);
  for (const block of packages) {
    const name = block.match(/^name = "([^"]+)"\r?$/m)?.[1];
    const locked = block.match(/^version = "([^"]+)"\r?$/m)?.[1];
    if (!name || !locked) throw Error('Unexpected Cargo.lock entry');
    if (['chrono', 'fxhash', 'proc-macro-error'].includes(name)) {
      throw Error('Unreviewed lockfile dependency ' + name);
    }
  }
  const { settings, vulnerabilities, warnings } = report;
  if (!(report.database?.['advisory-count'] > 0) || !packages.length ||
      report.lockfile?.['dependency-count'] !== packages.length ||
      ![settings.ignore, settings.target_arch, settings.target_os].every(v => Array.isArray(v) && !v.length) ||
      settings.severity !== null || !Array.isArray(settings.informational_warnings) ||
      !['notice', 'unmaintained', 'unsound'].every(k => settings.informational_warnings.includes(k)) ||
      !warnings || typeof warnings !== 'object' || Array.isArray(warnings)) throw Error('Incomplete or filtered RustSec report');
  if (vulnerabilities.found !== false || vulnerabilities.count !== 0 || !Array.isArray(vulnerabilities.list) ||
      vulnerabilities.list.length) throw Error('RustSec vulnerability detected');
  const graphs = [build, runtime].map((tree, index) => {
    const lines = tree.trim().split(/\r?\n/);
    const required = ['tauri', 'rusqlite', 'windows-sys'];
    if (index === 0) required.push('tauri-build');
    if (!lines[0].startsWith('calltrix v' + version + ' (') ||
        required.some(pkg => !lines.some(line => line.startsWith(pkg + ' v')))) {
      throw Error('Incomplete Cargo graph');
    }
    return lines.map(line => {
      const match = /^([\w-]+) v([^\s|]+)(?: \(.+\))?\|([^ ]*)(?: \(\*\))?$/.exec(line.trimEnd());
      if (!match) throw Error('Unexpected Cargo tree format');
      return { name: match[1], version: match[2] };
    });
  });
  const all = graphs.flat();
  const excluded = new Set(['chrono', 'glib', 'zbus', 'zbus_names', 'zvariant', 'zvariant_derive']);
  if (all.some(dep => excluded.has(dep.name))) throw Error('Excluded dependency present in Windows build');
  if (all.some(dep => dep.name === 'rand' && dep.version.startsWith('0.7.'))) {
    throw Error('Unreviewed legacy rand usage');
  }
  for (const [kind, entries] of Object.entries(warnings)) {
    if (!Array.isArray(entries)) throw Error('Malformed warning group');
    if (entries.length) {
      const { advisory, package: pkg } = entries[0] ?? {};
      throw Error('Unreviewed RustSec warning ' + (advisory?.id ?? kind) + ' ' + pkg?.name + ' ' + pkg?.version);
    }
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const cargo = args => execFileSync('cargo', args, { cwd: path.join(root, 'src-tauri'), encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024 });
  const version = assertVersions(versionEntries(root));
  if (process.argv.length !== 2 || process.platform !== 'win32' || process.arch !== 'x64') {
    throw Error('Run this command without arguments on Windows x64');
  }
  const { channel, target } = JSON.parse(readFileSync(path.join(root, 'package.json'), 'utf8')).calltrixRelease;
  const lock = readFileSync(path.join(root, 'src-tauri/Cargo.lock'), 'utf8');
  const report = JSON.parse(cargo(['audit', '--json', '--file', 'Cargo.lock']));
  const tree = edges => cargo(cargoTreeArgs('--locked', '--all-features', '--target', windows, '--edges', edges,
    '--prefix', 'none', '--format', '{p}|{f}'));
  verifyAudit(report, { version, channel, target },
    tree('normal,build,dev'), tree('normal,no-proc-macro'), lock);
  console.log('RustSec audit passed without warnings for Windows x64 ' + version + ' ' + channel);
}
