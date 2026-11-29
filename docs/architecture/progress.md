# Architecture progress log

Newest first. Each entry records the batch, the evidence, and what is still open.

## AG-002 — Registry access moves behind the platform seam (2026-11-29)

- Problem: `legacy_autostart.rs` and `source_probe.rs` opened HKCU/HKLM
  directly, so ADR 0002 held for Win32 syntax but not for registry semantics.
- Change: `platform::registry_environment`, `user_run_value`,
  `delete_user_run_value` and `clear_startup_approved` (Windows registry;
  empty/absent adapters on Unix and in the harness). Callers keep their
  policy: `legacy_autostart` still decides what to retire, `source_probe` still
  owns the user-before-machine precedence and the PATH merge.
- Red first: the widened guard named both files before the migration.
- Evidence: guard green; `legacy_autostart` 3, `source_probe` 6, platform 10
  tests pass; `cargo +stable-x86_64-pc-windows-msvc check` succeeds.
- Behavior kept: a missing `Run` key stays silent (`Ok(None)`/`Ok(false)`),
  and the StartupApproved record is only cleared after a successful delete.

## AG-001 — Platform seam covers window geometry (2026-11-29)

- Problem: `place_popover` in `lib.rs` reached into `windows::Win32` directly;
  the guard that enforces ADR 0002 only scanned `providers/`.
- Change: new `platform::set_window_rect` (Windows `SetWindowPos`; Unix falls
  back to Tauri setters). `place_popover` is now one call. The providers-only
  guard was replaced by `no_direct_win32_outside_platform`, which scans every
  Rust file except `platform/`.
- Red first: the new guard named `lib.rs` before the migration.
- Evidence: guard test green; `parse-tests` serial **1242 passed / 0 failed /
  21 ignored**; `cargo +stable-x86_64-pc-windows-msvc check` succeeds;
  frontend suite **303 passed**.
- Remaining: registry access (`winreg`) is still outside the seam — AG-002.

## Baseline — 2026-11-29

- Worktree: `D:/code/pane-arch`, branch `codex/arch-governance`, based on
  `08b9dfbb` (v0.13.0).
- `node --test tests/*.test.mjs`: **303 passed / 0 failed**.
- `pnpm build`: passed (existing warning: `index` chunk 1,550 kB).
- No source changes yet.
