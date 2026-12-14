import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export function versionEntries(root) {
  const json = (file) => JSON.parse(readFileSync(path.join(root, file), 'utf8').replace(/^\uFEFF/, ''));
  const cargo = readFileSync(path.join(root, 'src-tauri/Cargo.toml'), 'utf8');
  const lock = readFileSync(path.join(root, 'src-tauri/Cargo.lock'), 'utf8');
  const packageBlock = cargo.match(/\[package\]([\s\S]*?)(?=\n\[|$)/)?.[1] ?? '';
  const appLockBlock = lock.split('[[package]]').find((block) => /^\s*name\s*=\s*"calltrix"\s*$/m.test(block)) ?? '';
  const lockJson = json('package-lock.json');
  return {
    package: json('package.json').version,
    npmLock: lockJson.version,
    npmLockRoot: lockJson.packages?.['']?.version,
    cargo: packageBlock.match(/^version\s*=\s*"([^"]+)"/m)?.[1],
    cargoLock: appLockBlock.match(/^version\s*=\s*"([^"]+)"/m)?.[1],
    tauri: json('src-tauri/tauri.conf.json').version,
  };
}

export function assertVersions(entries) {
  const values = Object.values(entries);
  if (!values[0] || values.some((value) => value !== values[0])) {
    throw new Error('Application version mismatch across package/config/lock files.');
  }
  return values[0];
}

export function dependencyDifferences(root) {
  const lock = JSON.parse(readFileSync(path.join(root, 'package-lock.json'), 'utf8'));
  const differences = [];
  // Inspect the whole installed lock graph, including optional platform packages
  // when present. Absence of non-optional packages is a release-check failure.
  for (const [relative, expected] of Object.entries(lock.packages)) {
    if (!relative || expected.link) continue;
    const file = path.join(root, relative, 'package.json');
    const installed = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')).version : null;
    if ((installed === null && !expected.optional) || (installed !== null && installed !== expected.version)) {
      differences.push({ package: relative, installed, locked: expected.version });
    }
  }
  return differences;
}

export function snapshotPaths(files, deleted = []) {
  const removed = new Set(deleted);
  return [...new Set(files)].sort().filter((file) => {
    if (removed.has(file)) return false;
    if (!file || path.isAbsolute(file) || file.includes('\\') || file.includes(':') || file.split('/').some((part) => ['..', '.', '.git', '.aws', '.ssh'].includes(part.toLowerCase()))) {
      throw new Error('Unsafe source snapshot path.');
    }
    const name = path.posix.basename(file).toLowerCase();
    if ((name.startsWith('.env') && name !== '.env.example') ||
        /\.(pem|key|p12|pfx|jks|keystore|pcap|pcapng|har|dmp|wav|pdb|msi|exe|dll|zip|rar|7z)$/.test(name) ||
        /\.(db|sqlite3?)(-.+)?$/.test(name) || /\.log(?:[.-].+)?$/.test(name) || /^call-history.*\.csv$/.test(name) ||
        ['.npmrc', '.netrc', 'auth.json', 'credentials', 'credentials.json', 'accounts.json', 'contacts.csv', 'portable.id'].includes(name)) {
      throw new Error('Private environment/key material must not enter a source snapshot.');
    }
    return true;
  });
}

export function assertSnapshotSource(status, allowDirty = false) {
  if (status.length > 0 && !allowDirty) {
    throw new Error('Source tree is dirty. Commit and review it before creating a release candidate, or pass --allow-dirty explicitly.');
  }
}

export function snapshot(root, destination, { allowDirty = false } = {}) {
  const version = assertVersions(versionEntries(root));
  if (existsSync(destination)) throw new Error('Candidate directory already exists. Use a unique candidate name.');
  const git = (args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', env: { ...process.env, GIT_OPTIONAL_LOCKS: '0' } });
  const status = git(['status', '--porcelain=v1', '--untracked-files=all']);
  assertSnapshotSource(status, allowDirty);
  const fileArgs = allowDirty ? ['ls-files', '--cached', '--others', '--exclude-standard', '-z'] : ['ls-files', '--cached', '-z'];
  // A tracked deletion still appears in --cached until it is staged.
  const deleted = allowDirty ? git(['ls-files', '--deleted', '-z']).split('\0').filter(Boolean) : [];
  const files = snapshotPaths(git(fileArgs).split('\0').filter(Boolean), deleted);
  const source = path.join(destination, 'source');
  const canonicalRoot = realpathSync(root);
  mkdirSync(source, { recursive: true });
  const entries = [];
  for (const file of files) {
    const origin = path.join(root, file);
    if (!lstatSync(origin).isFile()) throw new Error('Snapshot requires regular source files; inspect links/submodules/deletions.');
    if (!realpathSync(origin).startsWith(canonicalRoot + path.sep)) throw new Error('Snapshot source escapes the repository through a link.');
    const target = path.join(source, file);
    mkdirSync(path.dirname(target), { recursive: true });
    copyFileSync(origin, target);
    entries.push({ path: file, sha256: createHash('sha256').update(readFileSync(target)).digest('hex') });
  }
  const sourceHash = createHash('sha256').update(JSON.stringify(entries)).digest('hex');
  const manifest = {
    schemaVersion: 1, version, createdAtUtc: new Date().toISOString(),
    sourceRevision: git(['rev-parse', '--verify', 'HEAD']).trim(),
    sourceDirty: status.length > 0,
    sourceHash, sourceFiles: entries, target: 'x86_64-pc-windows-msvc',
    qualification: 'NOT_RUN', distribution: 'NOT_AUTHORIZED',
  };
  writeFileSync(path.join(destination, 'source-manifest.json'), JSON.stringify(manifest, null, 2) + '\n');
  return manifest;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const command = process.argv[2] ?? 'check';
  try {
    if (command === 'check') {
      console.log('Application versions: ' + assertVersions(versionEntries(root)));
      const differences = dependencyDifferences(root);
      if (differences.length) {
        console.error(JSON.stringify({ dependencyDifferences: differences }, null, 2));
        process.exitCode = 1;
      } else console.log('Installed npm packages match the lockfile.');
    } else if (command === 'snapshot' && process.argv[3] && (process.argv.length === 4 || (process.argv.length === 5 && process.argv[4] === '--allow-dirty'))) {
      const destination = path.resolve(process.argv[3]);
      const manifest = snapshot(root, destination, { allowDirty: process.argv[4] === '--allow-dirty' });
      console.log(JSON.stringify({ destination, version: manifest.version, sourceHash: manifest.sourceHash, files: manifest.sourceFiles.length }));
    } else throw new Error('Usage: node scripts/release-candidate.mjs check | snapshot <new-directory> [--allow-dirty]');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
