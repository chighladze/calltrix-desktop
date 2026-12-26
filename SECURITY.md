# Security Policy

## Scope

Maintainers prioritize the current Windows alpha. There is no long-term
support commitment for previous development builds. The
[compatibility matrix](docs/COMPATIBILITY_MATRIX.md) describes experimental
TLS and SDES-SRTP support and the risks of unencrypted modes.

## Report a vulnerability privately

**Keep vulnerability details out of public issues, pull requests and
discussions.** Never include real credentials, personal information, phone
numbers, provider details, server addresses, logs, captures or profile files.

1. If the project has enabled GitHub private vulnerability reporting, open
   the repository's **Security** tab and select **Report a vulnerability**.
   See [GitHub's private reporting instructions](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/report-privately).
2. If that option is absent, ask the maintainer for a private reporting
   channel. If Issues is available, a public request should contain only
   “How can I contact the maintainers privately?” Wait for a verified
   private channel before sharing any details.
3. In the private report, describe the affected version, impact and minimal
   reproduction using synthetic data. Include a mitigation if known.

## Response targets

- Acknowledgement: within 72 hours
- Initial triage: within 7 days
- Remediation plan: as soon as impact is validated

## Disclosure

After a fix is available, maintainers coordinate responsible disclosure notes.

## Protect your data

Review the [privacy policy](docs/SECURITY_MODEL.md#privacy-policy) for local
storage, credentials, SIP and audio traffic, diagnostics and WebView2. Limit
access to the profile and backups. Use this alpha only on a trusted network.
