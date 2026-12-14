# Testing Strategy

## Pyramid
- Unit tests: stores, pure utilities, SIP helper logic.
- Integration tests: settings/database behavior and command boundaries.
- Smoke tests: register, make/receive call, hangup, call controls.

## Mandatory checks on PR
- Frontend lint/build/tests
- Rust fmt/clippy/tests

## Coverage policy (initial)
- Frontend unit coverage target: >= 60% on critical modules.
- Rust unit coverage target: >= 60% on critical modules.
- Raise thresholds incrementally each release.

## Local quality gate

Follow the [local setup](../CONTRIBUTING.md#local-setup) and
[frontend and Rust checks](../CONTRIBUTING.md#run-checks) before merging.
For a release candidate, separately record the
[packaged Windows checks](COMPATIBILITY_MATRIX.md#manual-evidence-required-per-release).

The shared JSON fixtures under `tests/contract/` are consumed by both
`src/types/contract.test.ts` and Rust model tests. Any IPC model change must
update the Rust model, TypeScript type, typed API wrapper, and fixture together.

Vitest includes both `.test.ts` and `.test.tsx` so renderer interaction tests
cannot silently fall outside the suite. Release helper checks run separately via
`npm run release:check`. Real PBX, USB/default-device switching, repeated calls,
renderer reload during a call and mixed-DPI placement require manual evidence.

## My Day

Run `npm run test:run -- src/pages/MyDayPage.test.tsx src/utils/myDay.test.ts src/types/contract.test.ts src/utils/api.smoke.test.ts`
and, in `src-tauri`, `cargo test --lib my_day`. Use synthetic accounts
for the following desktop checks.

- At 320 × 600, check all three themes and both time formats. Navigate by
  keyboard, expand sessions and hourly totals, and open Notes.
- Connect, refresh, disconnect and reconnect. Check the timer after sleep,
  relaunch, an offline period and local midnight. Switch the view between
  accounts and verify that the registered account stays unchanged.
- Compare completed calls with history, including a missed call, a local
  decline, a hold and a connection across midnight. Exit during a call and
  verify that the report and timing survive pending-history replay together.
- Check that simultaneous history and reminder events refresh the view and
  that incoming calls remain actionable while the 30-day summary loads.
