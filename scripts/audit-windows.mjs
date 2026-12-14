// Evaluate the full lockfile first. Only the Windows x64 release has a reviewed
// allowance. No --ignore flags, target filters or severity filters go to RustSec.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { assertVersions, versionEntries } from './release-candidate.mjs';

const windows = 'x86_64-pc-windows-msvc';
const registry = 'registry+https://github.com/rust-lang/crates.io-index';

// Previous maintenance warnings. Tighten allowances to a crate AND version.
const reviewed = new Map([
  ['RUSTSEC-2024-0370', 'proc-macro-error 1.0.4'],
  ['RUSTSEC-2025-0057', 'fxhash 0.2.1'],
  ['RUSTSEC-2025-0081', 'unic-char-property 0.9.0'],
  ['RUSTSEC-2025-0075', 'unic-char-range 0.9.0'],
  ['RUSTSEC-2025-0080', 'unic-common 0.9.0'],
  ['RUSTSEC-2025-0100', 'unic-ucd-ident 0.9.0'],
  ['RUSTSEC-2025-0098', 'unic-ucd-version 0.9.0'],
]);

// These must stay out of all Windows dependency graphs, including build
// scripts and proc macros. chrono is retained by a weak serde_with edge.
const lockOnly = new Map([
  ['RUSTSEC-2026-0543', 'chrono 0.4.43'],
  ['RUSTSEC-2026-0371', 'zbus_names 4.3.1'],
  ['RUSTSEC-2026-0370', 'zvariant 5.9.2'],
  ['RUSTSEC-2026-0372', 'zvariant_derive 5.9.2'],
]);

export function verifyAudit(report, scope, build, runtime, lock) {
  const { version, channel, target } = scope;
  if (version !== '0.1.0' || channel !== 'alpha' || target !== windows) {
    throw Error('RustSec allowance requires Windows x64 0.1.0 alpha');
  }
  const packages = lock.split(/^\[\[package\]\]\r?\n/m).slice(1);
  for (const block of packages) {
    const name = block.match(/^name = "([^"]+)"\r?$/m)?.[1];
    const locked = block.match(/^version = "([^"]+)"\r?$/m)?.[1];
    if (!name || !locked) throw Error('Unexpected Cargo.lock entry');
    for (const pair of lockOnly.values()) {
      if (pair.startsWith(name + ' ') && (pair !== name + ' ' + locked ||
          block.match(/^source = "([^"]+)"\r?$/m)?.[1] !== registry)) {
        throw Error('Unreviewed lockfile dependency ' + name);
      }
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
      return { name: match[1], version: match[2], features: match[3].split(',') };
    });
  });
  const all = graphs.flat();
  const excluded = new Set([...lockOnly.values()].map(value => value.split(' ')[0]));
  excluded.add('glib');
  if (all.some(dep => excluded.has(dep.name))) throw Error('Excluded dependency present in Windows build');
  const legacyRand = dep => dep.name === 'rand' && dep.version === '0.7.3';
  if (graphs[1].some(legacyRand) || all.some(dep => legacyRand(dep) && dep.features.includes('log'))) {
    throw Error('Unreviewed legacy rand usage');
  }
  const checked = [];
  for (const [kind, entries] of Object.entries(warnings)) {
    if (!Array.isArray(entries)) throw Error('Malformed warning group');
    for (const { kind: actual, package: pkg, advisory } of entries) {
      const id = advisory?.id;
      const pair = pkg.name + ' ' + pkg.version;
      if (actual !== kind || advisory?.informational !== kind ||
          advisory.package !== pkg.name || pkg.source !== registry) throw Error('Unreviewed RustSec finding');
      const allowed = kind === 'unmaintained' && (reviewed.get(id) === pair || lockOnly.get(id) === pair);
      // GTK's glib is outside the Windows graph. Legacy rand must remain a
      // build dependency without logging. Runtime rand must be patched.
      const glib = kind === 'unsound' && id === 'RUSTSEC-2024-0429' && pair === 'glib 0.18.5';
      const rand = kind === 'unsound' && id === 'RUSTSEC-2026-0097' && pair === 'rand 0.7.3' &&
        graphs[0].some(legacyRand);
      if (!allowed && !glib && !rand) throw Error('Unreviewed RustSec warning ' + id + ' ' + pair);
      checked.push(id + ' ' + pair);
    }
  }
  return checked;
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
  const tree = edges => cargo(['tree', '--locked', '--all-features', '--target', windows, '--edges', edges,
    '--prefix', 'none', '--format', '{p}|{f}']);
  const reviewedWarnings = verifyAudit(report, { version, channel, target },
    tree('normal,build,dev'), tree('normal,no-proc-macro'), lock);
  console.log('Reviewed RustSec warnings for Windows x64 ' + version + ' ' + channel, reviewedWarnings);
}
