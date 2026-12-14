import { execFileSync } from 'node:child_process';
import { copyFileSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { assertVersions, versionEntries } from './release-candidate.mjs';

const target = 'x86_64-pc-windows-msvc';
const override = 'src-tauri/tauri.portable.conf.json';

export function packagePortable(root, version) {
  if (!/^\d+\.\d+\.\d+(?:[-+][a-zA-Z0-9.+-]+)?$/.test(version)) {
    throw new Error('Invalid portable package version.');
  }
  const cargo = path.join(root, 'src-tauri/target');
  const output = path.join(cargo, 'portable');
  const name = `Calltrix-${version}-x64-Portable.zip`;
  const folder = 'Calltrix-Portable';
  const files = {
    'Calltrix.exe': path.join(cargo, target, 'release/calltrix.exe'),
    LICENSE: path.join(root, 'LICENSE'),
    'THIRD_PARTY_NOTICES.txt': path.join(root, 'THIRD_PARTY_NOTICES.txt'),
    'README.txt': path.join(root, 'scripts/portable-readme.txt'),
  };
  mkdirSync(output, { recursive: true });
  const staging = mkdtempSync(path.join(output, 'staging-'));
  try {
    mkdirSync(path.join(staging, folder));
    for (const [file, source] of Object.entries(files)) {
      if (!lstatSync(source).isFile()) throw new Error(`Expected a regular file for ${file}.`);
      copyFileSync(source, path.join(staging, folder, file));
    }
    // Use Windows' ZIP-capable bsdtar and name every entry, even in the fresh staging directory.
    const tar = path.join(process.env.SystemRoot, 'System32/tar.exe');
    const entries = Object.keys(files).map((file) => `${folder}/${file}`);
    execFileSync(tar, ['-a', '-cf', name, ...entries], { cwd: staging });
    const archive = path.join(output, name);
    renameSync(path.join(staging, name), archive);
    return archive;
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

function buildPortable(root) {
  if (process.platform !== 'win32') throw new Error('Build Calltrix Portable on Windows.');
  const version = assertVersions(versionEntries(root));
  const config = JSON.parse(readFileSync(path.join(root, override), 'utf8'));
  if (config.identifier !== 'com.calltrix.app.portable' || config.bundle?.active !== false) {
    throw new Error('Invalid portable build configuration.');
  }
  // An explicit target leaves the native NSIS build in target/release untouched.
  execFileSync(process.execPath, [
    'node_modules/@tauri-apps/cli/tauri.js', 'build', '--no-bundle', '--target', target,
    '--config', override, '--', '--locked',
  ], {
    cwd: root,
    env: { ...process.env, CARGO_TARGET_DIR: path.join(root, 'src-tauri/target') },
    stdio: 'inherit',
  });
  console.log(`Created ${packagePortable(root, version)}`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  buildPortable(fileURLToPath(new URL('../', import.meta.url)));
}
