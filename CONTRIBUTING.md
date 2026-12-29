# Contributing to Calltrix

Thanks for contributing to Calltrix.

## Prerequisites

- Node.js 24 with its bundled npm, matching the Windows packaging workflow.
- Current stable Rust with Cargo, Clippy and rustfmt. The crate declares Rust
  1.94 as its minimum. Windows x64 builds use the MSVC target.
- [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/),
  including Microsoft C++ Build Tools and WebView2 on Windows.

## Local setup

Run `npm ci` from the repository root to install the locked dependencies.
Use the [isolated development profile](README.md#development) when testing
the desktop app. Limit tests to synthetic data and a controlled test network.
Preserve the optimized Rust development profile used by the audio pipeline.

## Run checks

From the repository root, run the frontend checks. Include the release
checks for changes to versions, packaging or signing.

```sh
npm run lint
npm run build
npm run test:run
npm run release:check
```

From `src-tauri/`, run the Rust checks.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D clippy::correctness -D clippy::suspicious
cargo test --locked --all-targets --all-features
```

For documentation-only edits, check the affected instructions and links.
For runtime changes, add a focused regression test and record any manual
checks and remaining gaps. See the [testing strategy](docs/TESTING_STRATEGY.md).

## Suggested contribution workflow

- Create feature branches from `main`.
- Keep pull requests focused and small.
- Use a Conventional Commits subject such as `fix: keep contacts after restart`
  or `docs: explain Portable profile transfers`.
- For a focused pull request, prefer a squash merge if the repository allows
  it. Use a descriptive final subject and preserve contributor attribution.
  Check the repository's actual merge settings before merging.

## Project name and artwork

Use the Calltrix name to identify the upstream project. If you distribute
a modified build, identify the distributor and describe the changes. Choose
distinct branding where users could mistake your build for an official one.
Avoid implying project endorsement. Check the source and reuse terms of any
logo or icon before distributing it. When contributing artwork, include its
origin and license in the pull request.

## Pull request checklist

- [ ] Build passes locally
- [ ] Lint passes locally
- [ ] Tests added/updated where relevant
- [ ] Security/privacy impact assessed
- [ ] Docs updated (if behavior changed)

## Code review expectations

- At least 1 maintainer approval.
- CI checks must pass.
- No unresolved review comments.

## AI-assisted contributions

- You remain responsible for correctness, testing, privacy and licensing.
- Disclose material AI assistance in the pull request. Describe what it
  produced or reviewed, what a human verified and which checks ran.
- Never provide an AI tool with real credentials, customer data, account
  configuration, messages, recordings, packet captures or logs.
- Human maintainer review is mandatory for SIP/media state, credentials,
  permissions, migrations, destructive operations, signing and publication.

## Reporting issues

Use the [support guide](SUPPORT.md) and GitHub issue templates. Keep
personal data, credentials and provider configuration private.

## Security issues

Do not open public issues for vulnerabilities. Follow the
[private reporting policy](SECURITY.md).
