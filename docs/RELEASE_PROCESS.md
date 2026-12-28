# Release Process

## Versioning
Calltrix follows Semantic Versioning.

## Branch and tag policy
- Before release, protect `main`, require human review and verify that a
  maintainer can receive [private security reports](../SECURITY.md).
- Select a reviewed commit on `main`. Tags use `vX.Y.Z` and must match the
  version in the package, lockfiles and Tauri configuration.
- For the next alpha, use `v0.1.1` with the **Pre-release** option on GitHub.
  Keep it out of the stable download channel. The version alone does not
  identify the release channel.

## Release checklist
1. Update the [changelog](../CHANGELOG.md) and draft the release notes. For
   [v0.1.1](releases/v0.1.1.md), check the new UDP default, TCP and mixed
   mode, incoming call windows and the security indicator. Review the
   [v0.1.0 rollback precautions](releases/v0.1.1.md#upgrading-and-rolling-back),
   credential migration,
   [recovery file retention](SECURITY_MODEL.md#account-recovery) and vault
   cleanup under [ADR-0004](adr/0004-versioned-keychain-credential-references.md).
   Review [INVITE transaction ownership](adr/0005-call-owned-local-invite-operation.md),
   [Portable profile isolation and transfer](adr/0006-windows-portable-profile.md)
   and [verified SIP TLS and required SDES-SRTP](adr/0007-tls-sdes-srtp.md).
   These proposals need maintainer review.
2. Confirm CI green for lint/build/tests.
   Run `npm run release:check` to verify package/config/lockfile versions and
   installed dependencies. `npm run release:snapshot -- <new-directory>` may
   prepare a source manifest. Publication requires separate approval.
   The snapshot helper requires a clean tree by default. Its explicit
   `--allow-dirty` option also includes unignored untracked files. Inspect the
   manifest and copied contents for private data before sharing any candidate.
3. Verify the [security checks](../.github/workflows/security.yml). Run the
   [release checklist](../.github/workflows/release-checklist.yml) on the same
   commit. Review the Windows audit policy for this version and rerun the
   [dependency audit](#windows-x64-alpha-dependency-review) on the candidate.
   Resolve any failed checks before proceeding.
4. Inspect the [Windows packages](#windows-packages) for the candidate commit
   and record the [manual checks](COMPATIBILITY_MATRIX.md#manual-evidence-required-per-release).
   Confirm the rights to distribute the icons, sounds, libraries and installer
   components. Include required notices and any required source access.
   Review [branding](../CONTRIBUTING.md#project-name-and-artwork) and check
   that the website, release notes and [privacy policy](SECURITY_MODEL.md#privacy-policy)
   match the selected binaries and their actual signing status.
5. Obtain explicit maintainer approval before creating a tag or publishing.
   Review the four files and the notes in a draft release. Include known
   issues, signing status and upgrade instructions. When moving notes out of
   the source tree, replace relative links with links to the approved tag.

## Windows x64 Alpha dependency review

On Windows x64, install `cargo-audit` with
`cargo install cargo-audit --version 0.22.1 --locked` and run
`npm run audit:windows` at the repository root with network access.
The Security, Release Checklist and Windows packages workflows run this
check. A skipped job is not evidence of a passing audit.

For v0.1.1, verify that the [audit policy](../scripts/audit-windows.mjs)
is scoped to version `0.1.1`, channel `alpha` and target
`x86_64-pc-windows-msvc`. Recheck all findings for this candidate.
The channel and target are explicit in `package.json` under
`calltrixRelease`. Review any change to those fields, the application
version or the dependency policy before starting another release.

The Linux notification and single-instance plugins resolve to zbus 6.9.0
to address [RUSTSEC-2026-0724](https://rustsec.org/advisories/RUSTSEC-2026-0724.html).
The Windows graphs must stay free of zbus. The
[vendored single-instance plugin](../src-tauri/vendor/tauri-plugin-single-instance/README.md)
has a source digest in the notices check. Review any change to that directory,
including the upstream licenses, before updating its digest. Return to the
registry package when a compatible release uses the fixed D-Bus dependency.

The audit reads the full lockfile with no advisory exclusions. The following
unmaintained dependencies may be present in the lockfile only. Each must
be absent from both the Windows build and application dependency trees.

| Advisory | Locked version | Reason |
| --- | --- | --- |
| [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) | chrono 0.4.43 | Optional serde_with dependency. The application uses Jiff. |

Maintenance warnings for fxhash and proc-macro-error are restricted to
reviewed versions. The glib warning requires its absence from the Windows
graphs. The legacy rand 0.7.3 warning requires
a build-only dependency without the log feature. Vulnerabilities, withdrawn
crate versions, filtered reports and unreviewed findings block the check.
Run `node --test scripts/audit-windows.test.mjs` to test the rejection cases.
For any other release, start with `cargo audit --deny warnings` in
`src-tauri` and obtain a fresh review.

## Windows packages

[Private repositories](https://docs.github.com/en/billing/concepts/product-billing/github-actions)
use manual workflow dispatch to avoid unexpected runner usage. A maintainer
should check the remaining allowance before dispatching a workflow. After
publication, CI and Security also run on their configured pushes and pull
requests, and Security runs weekly.

In a public repository, [Windows packages](../.github/workflows/windows-packages.yml) runs on pushes to
`main` and `DEV`, pushes of `v*` tags, and manual dispatch. A tag must match
`vX.Y.Z` and all application versions exactly. A fresh Windows x64 runner
builds both packages with Node 24 and stable MSVC Rust. Pushes and default
manual runs produce unsigned files. Repository access is read-only.
The workflow never publishes a release. Before uploading the unsigned packages
or requesting signatures, it checks per-user NSIS install and uninstall on a
fresh GitHub-hosted Windows Server 2025 runner with WebView2. It also starts
Portable twice with a disposable profile, checks shutdown, moves the directory,
and verifies settings, synthetic contacts and history. The installer test
refuses to run on a workstation. A runner failure blocks the workflow.
These checks do not cover upgrades, Windows client editions, an absent
WebView2 runtime, live calls or physical audio devices.

To repeat the Portable check on Windows, close all Calltrix processes first.
Pass a trusted SHA-256 digest to `scripts/test-portable.ps1 -ExpectedSha256`
and add `-RunPortable` to launch. Without the switch the script only validates
the ZIP and synthetic data. The default input directory is
`src-tauri/target/windows-packages`. To test a preserved package set, use
`-PackagesPath` with the directory containing the ZIP and windows-release.json.

An optional [SignPath workflow](SIGNPATH.md) requires a separately approved
setup and an explicit manual run on protected `main`. Its final signed
artifact has its own name, fresh checksums and a verified manifest.
See the [current code signing policy](../README.md#code-signing-policy).

Open the successful run in GitHub Actions and download its
`Calltrix-windows-x64-<commit>-<attempt>` artifact within 14 days. Extract
the outer archive to get these four files.

- `Calltrix-<version>-x64-Setup.exe` is the renamed NSIS installer.
- `Calltrix-<version>-x64-Portable.zip` is the portable distribution.
- `SHA256SUMS.txt` lists SHA-256 digests for both files.
- `windows-release.json` records schema version 1, the application version,
  target, signing status and each package's filename, byte count and digest.

### Local reproduction

Use a clean Windows x64 checkout with the [build prerequisites](../CONTRIBUTING.md#prerequisites).
Run each command from the repository root in a fresh PowerShell 7 session.
Stop at the first failure. The path substitutions apply only to this shell.

```powershell
node scripts/windows-packages.mjs --check
$flags = @(
  "--remap-path-prefix=$HOME=build-user"
  "--remap-path-prefix=$($HOME.Replace('\','/'))=build-user"
  "--remap-path-prefix=$($PWD.Path)=calltrix"
  "--remap-path-prefix=$($PWD.Path.Replace('\','/'))=calltrix"
)
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
npm.cmd ci
npm.cmd run release:check
npm.cmd run audit:windows
cargo fetch --manifest-path src-tauri/Cargo.toml --locked --target x86_64-pc-windows-msvc
node scripts/third-party-notices.mjs
if ((Get-FileHash THIRD_PARTY_NOTICES.txt).Hash -ne (Get-FileHash src-tauri/target/notices-review/THIRD_PARTY_NOTICES.txt).Hash) {
  throw 'Review the generated third-party notices before building.'
}
npm.cmd run tauri -- build --bundles nsis -- --locked
npm.cmd run build:portable
npm.cmd run package:windows
```

The first command rejects stale build outputs. The generator checks the
installed npm modules and cached Rust dependencies for Windows x64. Review
changes to the generated file before updating the version-controlled
[third-party notices](../THIRD_PARTY_NOTICES.txt). Both distributions include
that file and the [MIT license](../LICENSE).

If both builds already ran from the same revision, use
`npm.cmd run package:windows` to stage them. It validates
the executable headers and compares all portable ZIP entries against the
build inputs. Keep the x64 executable in the target directory. The command
writes a fresh `src-tauri/target/windows-packages/` directory. Move any
previous staging directory aside before repeating this step.

For public distribution, review the exact commit, complete the release and
compatibility checks, and obtain maintainer approval. Never link a website
download to an expiring Actions artifact. Verify the public files against
the manifest before enabling downloads. Any change to the binaries, including
signing, requires new digests and accurate signing metadata.

## Local Windows Portable package

On Windows, run `npm run release:check`, then `npm run build:portable`.
The latter builds the MSVC x64 executable with the portable config and
creates `src-tauri/target/portable/Calltrix-<version>-x64-Portable.zip`.
The `Calltrix-Portable/` folder contains `Calltrix.exe`, `LICENSE`,
`THIRD_PARTY_NOTICES.txt` and [README.txt](../scripts/portable-readme.txt).
This unsigned ZIP contains no WebView2 runtime or user profile. Run the
normal NSIS build separately. Never redistribute a folder that has been
used to run the application.

Before release, check the [proposed profile design](adr/0006-windows-portable-profile.md)
and validate the extracted package with synthetic accounts. Record first and
repeat launches, moving the closed profile, a clean account on another PC,
unwritable media, interrupted writes, and a version upgrade. Verify that the
installed profile stays separate and that the download works on the exact
Windows version and CPU advertised. Packaging alone establishes no support
claim. Withhold either package if its own evidence is missing.

## Rollback
If a severe regression appears, disable the affected download and warn users
in the release notes. Keep the original tag intact. Issue a new patch version
with a new tag and checksums after validation and approval.

For v0.1.1, include the [profile rollback guidance](releases/v0.1.1.md#upgrading-and-rolling-back)
in any notice. v0.1.0 can discard the mixed-mode setting on save. Remind
users to keep their original profiles separate and expect password re-entry.
Changing transport on an account with stored messages requires a new account.
