# Architecture Decision Records

Architecture Decision Records (ADRs) capture durable Calltrix decisions and the
reasoning behind them. They prevent maintainers and coding agents from repeatedly
reopening settled choices without context.

## When An ADR Is Required

Create an ADR for a decision that changes or establishes:

- frontend/Tauri/SIP/RTP/database ownership boundaries;
- SIP dialog, messaging, media, or multi-account architecture;
- a public IPC command, event, or compatibility strategy;
- persistence, migration, retention, security, or permission policy;
- a major dependency or externally hosted service;
- a cross-platform lifecycle or release constraint.

Routine implementation details and easily reversible local refactors do not
need an ADR.

## Process

1. Copy `0000-template.md` to the next four-digit number and a short slug.
2. Start with status `Proposed` and link the related issue or pull request.
3. Record context, decision, alternatives, consequences, security/privacy
   impact, compatibility, validation, and rollback.
4. A maintainer changes the status to `Accepted` after review.
5. Never rewrite an accepted ADR to hide history. Add a new ADR and mark the old
   one `Superseded by ADR-NNNN`.

ADRs document decisions; architecture and code remain the operational source of
truth. Update `docs/ARCHITECTURE.md` when an accepted ADR changes the current
system description.
