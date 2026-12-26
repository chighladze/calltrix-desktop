# ADR-0004: Versioned Keychain Credential References

- Status: Proposed
- Date: 2026-08-05
- Owners: Calltrix maintainers
- Related: [Credential persistence](../ARCHITECTURE.md#proposed-credential-persistence-decision)

## Context

SIP account metadata and SIP passwords have different persistence and security
boundaries. Account metadata is committed to `accounts.json`; passwords belong
only in the OS credential store. Updating one mutable keychain entry and one
JSON file cannot be made atomic by either storage system. A process exit, power
loss, credential-store failure, or JSON replacement failure can otherwise leave
new account metadata paired with an old secret, or an old account paired with a
new secret.

Best-effort rollback is not a sufficient commit protocol. A second keychain
write can fail for the same reason as the first operation, and a restart cannot
reliably infer which mutable value existed before the failure. Credential
availability must therefore remain fail-closed whenever Calltrix cannot prove
that the secret is bound to the authoritative account identity.

The public `Account` and Tauri IPC contracts must not expose credential-store
identifiers. Existing installations also use a legacy mutable keychain slot and
may contain older account JSON without an internal credential reference. The
upgrade must preserve the keychain service identity, avoid a destructive bulk
migration, and keep passwords out of JSON, journals, logs, recovery notices,
and corrupt-file metadata.

A working-tree implementation exists for evaluation, but that does not accept
this decision. Migration, vault cleanup and retention of sensitive originals
require maintainer approval before merge or release.

## Decision

If this ADR is accepted, Calltrix will use immutable, versioned keychain slots
and make `accounts.json` the only commit point for the active credential
reference.

### Ownership and persisted model

- The public `Account`, `AccountPayload`, Tauri commands, and frontend types do
  not contain a credential reference.
- A Rust-only persisted DTO flattens the existing account fields and adds an
  optional `credentialRef`. The reference is opaque outside the settings
  persistence and keychain modules.
- Each replacement secret is written to a new slot. Published versioned slots
  are never overwritten in place.
- The OS keychain remains the only password store. `accounts.json` contains a
  reference, never a password or credential envelope.
- Account mutations are serialized. At most one cleanup journal may be active;
  another credential mutation fails closed until recovery removes it.

### Bound credential envelope

Each versioned keychain value contains a versioned envelope with the password
and a SHA-256 binding over the canonical authentication identity:

```text
SHA-256(profile || "\0" || registrar || "\0" || port || "\0" || username ||
        "\0" || domain || "\0" || authentication_username)
```

The UDP/plain RTP profile retains the original `v1` prefix. Under
[proposed ADR-0007](0007-tls-sdes-srtp.md), the binding uses `v2-tls-srtp`
for required SRTP and `v2-tls-rtp` for plain RTP over TLS signaling.
Unsupported combinations use a separate `v2-unsupported` prefix and cannot
register. A change of profile requires re-entry of a stored password.
These prefixes apply to the binding input only.

The serialized field names and envelope prefix are versioned. Reads reject an
unknown version, malformed envelope, unexpected field, invalid reference, or
binding mismatch. A mismatch is credential-unavailable state, not an absent
password and never permission to reuse or rebind the secret.

The hash prevents accidental association with changed metadata; it is not a
MAC and does not defend against a compromised host or credential store. The OS
keychain remains the confidentiality and integrity boundary for the envelope.

### Commit and cleanup protocol

For add, password replacement, authentication-binding change, or password
removal:

1. Validate the account, account ID, proposed reference, and binding.
2. Atomically write a private journal with its schema version, transaction ID,
   account ID, operation, expected states before and after the change, and
   `cleanup_pending` phase. Each state records account absence, a legacy
   slot or a versioned reference.
3. For a replacement, write the bound envelope to a fresh versioned keychain
   slot. Removal uses no new slot.
4. Atomically replace `accounts.json` with the candidate internal DTO. This is
   the commit point.
5. Read the committed reference from `accounts.json` and delete only the
   non-authoritative slot, or the legacy live slot after migration.
6. Remove the journal after cleanup succeeds. Cleanup failure retains the
   journal for a later restart and does not roll back the committed account.

An edit that preserves the credential writes neither a new slot nor a journal;
it commits only account metadata. No recovery path may promote a keychain slot
or rewrite `accounts.json` based on journal contents.

### Recovery state machines

`accounts.json` is authoritative after every restart:

| Durable state | Authoritative credential | Recovery action |
| --- | --- | --- |
| No journal | Reference in `accounts.json` | Load only that slot and verify its envelope binding. |
| Missing file, no recovery marker, interrupted first add | No committed account | Clean up only the uncommitted new slot of a valid add. |
| Missing file with pending remove, replace or migration | Unknown | Keep the journal and slots. Lock account changes until recovery. |
| Journal exists; JSON points to old reference | Old slot | Delete the uncommitted new slot, then remove the journal. |
| Journal exists; JSON points to new reference | New slot | Delete the obsolete old or legacy slot, then remove the journal. |
| Journal references neither committed value | None can be inferred | Quarantine redacted journal metadata, perform no keychain deletion, and fail closed. |
| Committed reference is missing, malformed, or binding-mismatched | None | Mark the account credential unavailable and require retry or re-entry. |

Credential availability has three runtime states:

- `Absent`: the authoritative lookup succeeded and no secret exists;
- `Present`: the authoritative slot exists and its envelope binding matches;
- `Unavailable`: lookup failed or the reference/envelope/binding cannot be
  trusted.

Only `Absent` permits an identity edit without a replacement password. An
account marked `hasPassword` stays unavailable when its slot is missing.
`Unavailable` blocks registration and reuse of the unverified credential.
The candidate permits explicit password re-entry when storage is writable.

### Private files and corruption

- `accounts.json`, the cleanup journal, redacted quarantine metadata, and their
  temporary files are private. Unix files use mode `0600`. The Windows
  candidate sets a protected DACL granting full access to the owner,
  SYSTEM and Administrators. Verify the effective permissions and obtain
  maintainer approval for that access before release.
- Private writes use a same-directory, create-new temporary file, file sync,
  atomic replacement, final permission hardening, and parent-directory sync
  where the platform provides it.
- Before moving a corrupt or oversized `accounts.json`, write the private
  `accounts.recovery-required.json` marker. Move the original by rename to
  `account-recovery-<UUID>/accounts.json`. Each historical
  `accounts.corrupt-*.bak` moves to its own such folder as `legacy.bak`.
  Restrict access to both the original and the directory. Read or move
  failures lock account writes. Recovery notices warn about possible passwords.
- When the account file is quarantined, trust no credential reference from
  its body and expose no accounts for registration. Even a valid cleanup
  journal cannot prove which slot is obsolete. Keep the slots and require
  recovery or explicit account re-entry. On re-entry, quarantine a remaining
  journal as redacted metadata before allowing the new account write.
- A malformed, unknown-version, or contradictory journal cannot drive keychain
  deletion or change the account commit point. Recovery may retain only
  redacted quarantine metadata; orphan-slot cleanup is deferred.
- The earlier draft proposed deleting historical raw backups. The current
  proposal preserves originals for private recovery. It creates no extra
  raw copy and sets no automatic expiry for these folders.

### Legacy migration

Older files may contain passwords. Before the first sanitized rewrite, check
every such row against the vault. For plaintext with no reference, only a
vacant legacy slot can be populated, using a bound envelope and a read-back
check. A user-dependent `v1:` value requires a pre-existing bound slot that
matches both identity and decoded password. On conflict or uncertainty keep
the original file and lock writes. A retry can reuse matching staged slots.

Once the file contains no password material, migration proceeds per account
at startup. When account resolution encounters an account without
`credentialRef`, it loads the existing legacy live slot through the current
keychain service identity. Readable accounts may migrate independently while an
unavailable account remains untouched. For an eligible secret, Calltrix writes
a fresh versioned slot, commits its reference through `accounts.json`, then
deletes the legacy slot as cleanup. Failure before the JSON commit keeps the
legacy slot authoritative; failure after commit keeps the journal so the legacy
slot can be removed later.

Unavailable, malformed, or binding-mismatched legacy state is not migrated and
cannot be rebound. It remains unavailable until the user retries or re-enters
the password. Migration does not write password material to disk and does not
change the keychain service identity.

## Alternatives Considered

### A. Mutable live slot with best-effort rollback

Keep one stable keychain username per account, overwrite it before writing
`accounts.json`, and try to restore the previous value if JSON persistence
fails.

Rejected. A process exit loses the in-memory previous secret, rollback is a
second fallible credential-store mutation, and restart cannot determine whether
the mutable value belongs to the old or new account identity.

### B. Staged slot followed by promotion to a mutable live slot

Write a temporary staged slot, commit account JSON, then copy or rename the
secret into a stable live slot and remove staging data.

Rejected. Common credential-store APIs do not provide an atomic cross-entry
rename. Promotion reintroduces a mutable second commit point, adds another
secret copy, and leaves ambiguous crash states around copy/delete ordering.

### C. Immutable versioned slots with a JSON commit point

Write every replacement to a new slot, commit only its reference in
`accounts.json`, and use a cleanup-only journal to delete whichever slot the
committed JSON does not reference.

Selected, pending human approval. It provides one authoritative commit point,
makes recovery deterministic without storing a password in the journal, and
turns post-commit failures into safe orphan cleanup rather than credential
rollback. The costs are an internal persisted DTO, additional keychain entries,
a private journal, and explicit migration/downgrade handling.

## Consequences

- Cross-store account/credential updates have a deterministic commit point and
  restart outcome.
- Credential changes fail closed instead of silently rebinding an unknown
  secret.
- Cleanup can be retried after restart without undoing committed account data.
- Failed cleanup may leave an orphaned versioned slot. Calltrix favors an
  inaccessible orphan over deleting a possibly authoritative secret.
- Settings persistence owns the DTO, journal, migration, and cleanup lifecycle;
  SIP runtime and frontend code consume only the resolved public account.
- Account mutations perform extra durable file and keychain operations and may
  be unavailable while recovery is pending.
- Operators need redacted recovery notices and bounded diagnostics; no tooling
  may enumerate or export password values.
- Acceptance requires a human decision on migration, vault cleanup and
  recovery file retention. The working-tree prototype sets no precedent.

## Security And Privacy

- New passwords belong only in the OS credential store and process memory.
  Exclude them from persisted account data, journals, quarantine metadata,
  logs and IPC responses. Tests must use synthetic values.
- Credential references, account IDs, and binding hashes are sensitive local
  metadata. References remain internal and must be redacted from logs and user
  diagnostics.
- Journal input is untrusted persisted data. Schema version, phase, ID length
  and character set, reference ownership, and agreement with committed JSON are
  validated before any deletion.
- Recovery never follows a journal-provided reference unless it is structurally
  valid, belongs to the journal account, and exactly matches the old/new
  relationship anchored by `accounts.json`.
- SHA-256 binding detects metadata mismatch but is not cryptographic host
  attestation. A compromised OS account or keychain is outside the security
  model.
- Private file permissions and ACLs require platform-specific verification. No
  new Tauri permission, network endpoint, telemetry, or external service is
  introduced by this decision.
- Retained originals or unverified legacy files can still contain passwords.
  Moving a Portable profile can also move these files. Disclose the
  [recovery precautions](../SECURITY_MODEL.md#account-recovery) before release.

## Compatibility And Migration

The public Account/IPC contract and account JSON field names remain backward
compatible; only the internal stored DTO adds optional `credentialRef`.
Unmigrated accounts continue to use the legacy keychain lookup until their
account-scoped migration succeeds.

An older binary does not understand versioned references and looks only at the
legacy live slot. After successful migration and legacy cleanup, a direct
downgrade can therefore load account metadata but cannot load the password.
Downgrade requires one of these maintainer-approved paths while the newer binary
can still resolve the secret:

1. a versioned downgrade bridge that recreates the legacy live slot with the
   verified bound secret and records completion without putting it in JSON; or
2. explicit password re-entry after downgrade.

Stopping all Calltrix processes is required before upgrade, bridge, rollback,
or downgrade. Editing `credentialRef` manually, copying a lockfile, or restoring
only one side of the account/keychain state is unsupported.

The migration and downgrade bridge require human approval and Windows
credential-store evidence. Unix `0600` behavior and Windows ACL behavior must
be validated independently before expanding platform support.

## Validation

Acceptance requires new deterministic evidence; this Proposed ADR does not
claim that any of the following currently passes:

- Unit tests for envelope versioning, canonical SHA-256 binding, malformed
  envelopes, binding mismatch, credential-reference validation, and the
  absent/present/unavailable state transitions.
- Fault-injection coverage at journal write, new-slot write, account temporary
  write/sync/replace, old-slot deletion, and journal deletion for add, replace,
  remove, preserve, and lazy migration flows.
- Restart tests proving that JSON-old cleans only new, JSON-new cleans only old,
  and contradictory or corrupt journals delete no credential.
- Concurrency tests proving one serialized account mutation and one cleanup
  journal, including retry after keychain unavailability.
- Corrupt-account tests proving the original is preserved without copying, no
  corrupt reference is used, registration remains disabled, and a simultaneous
  journal causes no keychain deletion.
- Restart tests for marker creation, discovery and movement of legacy raw
  backups, failed moves, duplicate fields, missing commit files, incomplete
  reads and user-visible recovery.
- Permission tests for Unix `0600` on temporary/final/journal/quarantine files
  and Windows DACL enforcement including recovery folders and their contents.
- Upgrade tests for legacy live-slot and legacy disk-password cases without
  password serialization, plus downgrade bridge and password re-entry tests.
- Log, diagnostics, IPC, and fixture scans proving that passwords, envelopes,
  account IDs, credential references, and raw corrupt bodies are not exposed.
- The repository frontend and Rust quality gates, dependency audit, packaged
  Windows restart/fault scenarios, and maintainer security review.

## Rollback

Before any account is migrated, the implementation can be removed with no data
change. After migration, rollback and downgrade are equivalent: stop all
processes, run an approved bridge that recreates verified legacy live slots, or
require password re-entry. Preserve versioned slots until bridge completion is
durably recorded; never delete them based only on a journal or an older binary.

If the design is rejected before release, remove the prototype DTO, journal,
versioned-slot, envelope, migration, and cleanup code together. Restore the
previous reader only after confirming that no developer/test profile contains
migrated credentials, or clear those synthetic credentials and re-enter them.

If an accepted implementation later needs replacement, supersede this ADR.
Do not rewrite its migration or destructive-retention history.
