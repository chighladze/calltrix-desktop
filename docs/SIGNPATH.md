# Signing Calltrix with SignPath Foundation

**Local integration, disabled by default.** Review the [Foundation terms](https://signpath.org/terms)
before applying. Signing is separate from publishing.
Existing Windows builds remain unsigned. The Foundation controls the certificate and
private key. Never upload a PFX, passwords, a personal access token or a user profile.

## First alpha and eligibility

The [Foundation's eligibility conditions](https://signpath.org/terms) require
an existing release in the form the project wants to sign. A local build
or a draft alone does not establish eligibility. If maintainers approve an
unsigned first alpha after the [release checks](RELEASE_PROCESS.md), label
the packages as unsigned. Keep links to the released source, installer,
Portable ZIP and documentation for the application. Do not describe the
project as approved or signed in advance.

Before applying, review the complete license and redistribution evidence
for the application and bundled components. Confirm that all team members
use multifactor authentication for repository and SignPath access. Identify
the authors, reviewers and signing approvers. Record any outstanding
eligibility questions for the Foundation.

After acceptance, update the [Code signing policy](../README.md#code-signing-policy)
on the project home page and link it by that name on download and release
pages. Include the Foundation's required attribution with the specified
links, actual roles and members or groups, and the
[privacy policy](SECURITY_MODEL.md#privacy-policy). Review the disclosure
for Microsoft WebView2 and any other services included in that release.

## Configure once after approval

1. Review the exact repository and owner with the Foundation. The
   [Windows packages workflow](../.github/workflows/windows-packages.yml) currently
   allows signing only from protected `main` in `chighladze/calltrix-desktop`. If the
   official repository changes, review and update this guard and the server policy.
2. In SignPath, link the approved project to the
   [GitHub.com Trusted Build System](https://docs.signpath.io/trusted-build-systems/github).
   Restrict origin to the official repository, workflow and branch. Require
   GitHub-hosted runners and manual approval. If audit log verification is
   enabled, grant the SignPath GitHub App access only to the approved repository.
3. Create two [artifact configurations](https://docs.signpath.io/artifact-configuration/syntax)
   with the exact slugs and XML below. Validate both with SignPath before use.
   Both use the default outer ZIP created by `upload-artifact`, a required
   `version` parameter and exact Calltrix product metadata.

   | Slug and source | Files requested for Authenticode signing |
   | --- | --- |
   | [calltrix-windows-apps](../.github/signpath/calltrix-windows-apps.xml) | Installed and portable application executables |
   | [calltrix-windows-nsis](../.github/signpath/calltrix-windows-nsis.xml) | One versioned NSIS installer |

4. Assign named human approvers. Give a dedicated [CI user](https://docs.signpath.io/users)
   only the submitter role for the approved signing policy. Confirm timestamping
   and the signing certificate SHA-256 fingerprint directly with SignPath.
5. In GitHub, protect `main` and require review for workflow, build and packaging
   changes. Configure a [protected environment](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/manage-environments)
   called `signpath`. Allow only the `main` branch, exclude tags, require a trusted
   reviewer and disable bypass where available. Put the token only in this
   environment. Do not create a repository or organization secret of the same name.

   | GitHub setting | Value |
   | --- | --- |
   | Environment secret `SIGNPATH_API_TOKEN` | CI submitter token |
   | Environment variable `SIGNPATH_ORGANIZATION_ID` | SignPath organization ID |
   | Environment variable `SIGNPATH_PROJECT_SLUG` | Approved project slug |
   | Environment variable `SIGNPATH_SIGNING_POLICY_SLUG` | Manually approved signing policy slug |
   | Repository variable `SIGNPATH_CERT_SHA256` | 64 hex digits of the approved leaf certificate SHA-256, without separators |
   | Repository variable `SIGNPATH_ENABLED` | Set to `true` last, after review |

   The three environment variables are GitHub configuration variables under
   **Settings → Environments → signpath**. Repository variables belong under
   **Settings → Secrets and variables → Actions → Variables**. The verification
   jobs need the public fingerprint but have no access to the submitter token.

## Request and verify a candidate

1. Review the release commit, version and CI results. Run **Actions → Windows
   packages → Run workflow** on `main` with the signing checkbox selected.
   Pushes, tags and ordinary manual builds remain unsigned. Start a fresh run
   after a failure. Signing is disabled on reruns.
2. Approve the protected environment and review each SignPath request against
   the same workflow run, commit, version and artifact paths. The first request
   covers both applications. After verification, a separate runner bundles the
   installed EXE without recompiling and compares the embedded payload. The
   second request covers the installer. Each SignPath action waits up to one hour.
3. Use only the final `Calltrix-windows-x64-signed-<commit>-<attempt>` artifact
   from a successful run. It expires after 14 days. Intermediate artifacts expire
   after one day and must never be distributed as release packages.
4. Recheck the installer and both applications on clean Windows. Review the
   timestamp, publisher and fingerprint, perform the [release checks](RELEASE_PROCESS.md)
   and compare the final SHA-256 hashes. SignPath signs the portable executable
   inside the ZIP. The ZIP itself has a SHA-256 checksum.
5. A signed run creates no tag, release or website deployment. After separate
   publication approval, use only the final manifest and matching public files.
   Link the confirmed Code signing policy from the homepage, download section
   and release page. Never edit the manifest by hand to indicate signing.

## Local checks and failure handling

Run these commands from the repository root on Windows with PowerShell 7.

```powershell
npm.cmd run release:check
pwsh.exe -NoProfile -NonInteractive -File scripts/verify-signpath.test.ps1
actionlint .github/workflows/windows-packages.yml
```

The signing path requires 7-Zip in `C:\Program Files\7-Zip`. Tauri 2.10 patches
the executable during NSIS packaging and restores its unpatched copy afterward.
The first signing input is therefore extracted from the installer. During
rebundling Tauri can warn that the placeholder was already replaced. The
workflow checks the bundle markers and the embedded bytes before and after
signing. Revalidate this behavior on Tauri upgrades.

An invalid signature, missing timestamp, wrong certificate, swapped application
or mismatched package stops the signed build. For a certificate rotation, verify
the new fingerprint independently and review it before updating GitHub. To
disable signing, turn off `SIGNPATH_ENABLED`, cancel active runs and reject
outstanding requests. Revoke the CI token in SignPath and remove the environment
secret if access must be withdrawn. Unsigned builds remain available.
