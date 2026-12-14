import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { assertVersions, versionEntries } from './release-candidate.mjs';
import { packagePortable } from './build-portable.mjs';

const target = 'x86_64-pc-windows-msvc';

export function packagePaths(root, version, ref = '') {
  if (!/^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(version)) {
    throw new Error('Windows packages require a canonical X.Y.Z version.');
  }
  if (ref.startsWith('refs/tags/') && ref !== `refs/tags/v${version}`) {
    throw new Error(`Windows package tag must match v${version}.`);
  }
  const cargo = path.join(root, 'src-tauri/target');
  const prefix = `Calltrix-${version}-x64`;
  return {
    installer: path.join(cargo, 'release/bundle/nsis', `Calltrix_${version}_x64-setup.exe`),
    installedApp: path.join(cargo, 'release/calltrix.exe'),
    signingInputs: path.join(cargo, 'signpath-apps'),
    portable: path.join(cargo, 'portable', `${prefix}-Portable.zip`),
    executable: path.join(cargo, target, 'release/calltrix.exe'),
    output: path.join(cargo, 'windows-packages'),
    setupName: `${prefix}-Setup.exe`,
  };
}

export function checkCleanBuild(paths) {
  if ([paths.installer, paths.installedApp, paths.portable, paths.executable, paths.signingInputs, paths.output].some(existsSync)) {
    throw new Error('Windows CI requires a clean checkout without previous build outputs.');
  }
}

function readInput(file) {
  if (!lstatSync(file).isFile() || realpathSync(file) !== file) {
    throw new Error('Expected a regular package input without links.');
  }
  const bytes = readFileSync(file);
  if (!bytes.length) throw new Error('Empty package input.');
  return bytes;
}

function checkExecutable(bytes, requireX64) {
  // The NSIS launcher itself may be 32-bit even when the installed program is x64.
  const header = bytes.length >= 64 ? bytes.readUInt32LE(60) : 0;
  if (header < 64 || header + 6 > bytes.length || bytes.readUInt16LE(0) !== 0x5a4d ||
      bytes.readUInt32LE(header) !== 0x4550 || (requireX64 && bytes.readUInt16LE(header + 4) !== 0x8664)) {
    throw new Error('Invalid Windows executable or unexpected architecture.');
  }
}

function checkPortable(root, paths) {
  const tar = path.join(process.env.SystemRoot, 'System32/tar.exe');
  const expected = {
    'Calltrix-Portable/Calltrix.exe': paths.executable,
    'Calltrix-Portable/LICENSE': path.join(root, 'LICENSE'),
    'Calltrix-Portable/THIRD_PARTY_NOTICES.txt': path.join(root, 'THIRD_PARTY_NOTICES.txt'),
    'Calltrix-Portable/README.txt': path.join(root, 'scripts/portable-readme.txt'),
  };
  const names = execFileSync(tar, ['-tf', paths.portable], { encoding: 'utf8' }).trimEnd().split(/\r?\n/);
  if (names.sort().join('\n') !== Object.keys(expected).sort().join('\n')) {
    throw new Error('Unexpected portable archive entries.');
  }
  for (const [name, file] of Object.entries(expected)) {
    const original = readInput(file);
    if (file === paths.executable) checkExecutable(original, true);
    const archived = execFileSync(tar, ['-xOf', paths.portable, name], { maxBuffer: original.length + 1 });
    if (!original.equals(archived)) throw new Error('Portable archive does not match the build.');
  }
}

// Tauri patches the NSIS payload, then restores the original release executable.
// Signing the restored file would invalidate its signature on the next bundle.
export function prepareSigningInputs(root, version, ref) {
  const paths = packagePaths(realpathSync(root), version, ref);
  const sevenZip = path.join(process.env.ProgramFiles, '7-Zip', '7z.exe');
  const installed = execFileSync(sevenZip, ['x', '-tNsis', '-so', paths.installer, '-ir!calltrix.exe'], {
    maxBuffer: 128 * 1024 * 1024,
  });
  const portable = readInput(paths.executable);
  checkExecutable(installed, true);
  checkExecutable(portable, true);
  if (!installed.includes('__TAURI_BUNDLE_TYPE_VAR_NSS') ||
      installed.includes('__TAURI_BUNDLE_TYPE_VAR_UNK') ||
      !portable.includes('__TAURI_BUNDLE_TYPE_VAR_UNK')) {
    throw new Error('Expected distinct, bundle-ready NSIS and portable applications.');
  }
  mkdirSync(paths.signingInputs);
  for (const [source, data] of [[paths.installedApp, installed], [paths.executable, portable]]) {
    const relative = path.relative(path.dirname(paths.signingInputs), source);
    const dest = path.join(paths.signingInputs, relative);
    mkdirSync(path.dirname(dest), { recursive: true });
    writeFileSync(dest, data, { flag: 'wx' });
  }
}

export function stageWindowsPackages(root, version, ref, mode = 'unsigned') {
  root = realpathSync(root);
  const paths = packagePaths(root, version, ref);
  if (existsSync(paths.output)) throw new Error('Move the previous windows-packages directory aside first.');
  if (mode === 'signpath') {
    const verifier = fileURLToPath(new URL('./verify-signpath.ps1', import.meta.url));
    execFileSync('pwsh.exe', ['-NoProfile', '-NonInteractive', '-File', verifier, '-Stage', 'Packages'], {
      cwd: root, stdio: 'inherit',
    });
    // Rebuild the ZIP from the verified executable. Never reuse unsigned metadata.
    if (existsSync(paths.portable)) throw new Error('Expected a clean portable output path.');
    packagePortable(root, version);
  } else if (mode !== 'unsigned') {
    throw new Error('Unknown Windows packaging mode.');
  }
  const setup = readInput(paths.installer);
  const zip = readInput(paths.portable);
  checkExecutable(setup, false);
  if (zip.length < 4 || zip.readUInt32LE() !== 0x04034b50) throw new Error('Expected a portable ZIP.');
  checkPortable(root, paths);

  const staging = mkdtempSync(paths.output + '-');
  const write = (name, data) => writeFileSync(path.join(staging, name), data, { flag: 'wx' });
  const add = (fileName, data) => {
    write(fileName, data);
    return { fileName, bytes: data.length, sha256: createHash('sha256').update(data).digest('hex') };
  };
  try {
    const installer = add(paths.setupName, setup);
    const portable = add(path.basename(paths.portable), zip);
    const manifest = { schemaVersion: 1, version, target, signed: mode === 'signpath', installer, portable };
    write('SHA256SUMS.txt', [installer, portable].map((item) => `${item.sha256}  ${item.fileName}\n`).join(''));
    write('windows-release.json', JSON.stringify(manifest, null, 2) + '\n');
    renameSync(staging, paths.output);
    return paths.output;
  } catch (error) {
    rmSync(staging, { recursive: true, force: true });
    throw error;
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const version = assertVersions(versionEntries(root));
  const option = process.argv[2];
  if (process.argv.length > 3) throw new Error('Expected at most one packaging option.');
  if (option === '--check') {
    checkCleanBuild(packagePaths(root, version, process.env.GITHUB_REF));
  } else if (process.platform === 'win32' && option === '--signing-inputs') {
    prepareSigningInputs(root, version, process.env.GITHUB_REF);
  } else if (process.platform === 'win32' && (!option || option === '--signed')) {
    const mode = option === '--signed' ? 'signpath' : 'unsigned';
    console.log(`Staged ${stageWindowsPackages(root, version, process.env.GITHUB_REF, mode)}`);
  } else {
    throw new Error('Run npm run package:windows on Windows after building both packages.');
  }
}
