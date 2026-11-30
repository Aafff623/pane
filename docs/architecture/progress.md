# Architecture progress log

Newest first. Each entry records the batch, the evidence, and what is still open.

## Review follow-up (2026-11-30)

- Operational config readers use the primary file. The settings editor still
  recovers from the backup. A recovered proxy retains its address with the
  switch off, including when startup writes the recovered settings back.
- One/New API store transactions capture current card ids under the store lock,
  including the site id used by dashboard-token-only cards. The application
  command module owns config, alert and cache effects. Settings and the board
  recognize the same token-only card and clean up its local configuration on
  transitions to key cards.
- Unix window placement compiles against the harness stub. Ordinary Windows
  state writes retry confirmed sharing and lock conflicts. Short mask previews
  hide four-character values in full.
- Fact synchronization accepts prerelease versions and preserves README line
  endings. It updates the Cargo lock entry and rejects malformed generation
  regions before writing. CI runs parser tests serially and loads 80 families
  for the family gate. Demo provenance covers the app source tree, bridge and
  build inputs. The site uses Next.js 16.4.5.
- Local verification: 331 frontend tests, 9 site tests, and 1,247 parser tests
  passed (21 ignored). After the final changes, 135 parser tests and 164 MSVC
  application tests passed again. The demo and both frontends built, and the
  website production-dependency audit reported zero findings. Desktop owner
  acceptance is pending.
- Windows development smoke test: the tray icon summoned the popover and
  Alt+2 toggled it in both directions. A settings change propagated both ways
  between the popover and panel. A temporary loopback One/New API site passed
  creation, token-only refresh, rename, token rotation, API-key add and delete,
  and site deletion with cache and config cleanup.

## Owner decisions closed — masks and dead skeletons (2026-11-29)

- **AG-009**: `secret_identity.rs` now has one `mask_secret` algorithm and
  three named policies: `mask_api_key` (3-char head), `mask_login_token`
  (4-char head) and `mask_vault_key` (6-char head with its own short-value
  stars). The five local `mask_key`/`mask_token` copies and their tests are
  deleted; the centralized tests include a non-ASCII case that would have
  panicked under the old byte slicing. Visible change: login/codex tokens of
  12+ characters now show a 4-character head, matching cursor/antigravity.
- **Dead skeletons**: `error.rs` (structured `AppError`, no callers) and
  `fetch_strategy.rs` (unwired pipeline, 3 tests) are deleted. The fetch
  taxonomy and retry/fallback rules it encoded moved to
  `docs/project-facts.md` under "Fetch failure semantics" so the knowledge
  survives without dead code. `lib.rs` and `parse-tests` no longer declare
  either module.
- Clippy pass over the new modules fixed the remaining nits: the panel-bounds
  coalescer no longer keeps an unused `Option`, `state_file` uses
  `io::Error::other`, the One/New API test-only wrapper is annotated, and the
  new doc comments are lint-clean. The new modules are rustfmt-clean.
- Evidence: harness serial **1246 passed / 0 failed / 21 ignored**; full app
  lib suite serial **1247 passed / 0 failed / 21 ignored**; MSVC check and
  clippy pass for the new modules; architecture rules hold; frontend suite
  **325 passed**; `pnpm build` passes.

## Convergence audit — 2026-11-29

All task-pool rows are closed. The only remaining item is the `main.ts`
composition-root continuation, which is a sequence of future UI-acceptance
batches rather than an open defect.

| Acceptance criterion | Artifact / evidence |
| --- | --- |
| One authority per concept | `provider_catalog.rs` (families), `config.rs` (settings), `state_file.rs` (writes), `account_index.rs` (identity views), `text_scrub.rs` / `secret_identity.rs` (shared primitives); cross-surface gates retained |
| Canonical implementation | One atomic writer (20 sites migrated); one config reader (3 external readers routed); the login/One-New-API/window/tooltip/lens modules each own one responsibility |
| Deep modules | `providers/onenewapi/commands.rs` (policy vs effects), `window_shell.rs`, `src/ui/tooltips.ts` (`tipPosition` pure), `src/liquidGlass.ts` (`lensField` pure) |
| No unapproved cycles | `accounts↔secretstore`, `keyvault↔search_keys`, `httpapi↔limits` broken; `architecture-rules.mjs` rejects all three edges |
| Locality of change | Provider commands and their 19 tests live together; config keys/defaults/persist in one file; window geometry in one file |
| Deletion over accumulation | Old writers, local readers, duplicate refresh-minutes, moved commands and moved tests are deleted; no forwarding copies left |
| Enforceable architecture | `architecture-rules.mjs` (leaf→main, platform seam, forbidden crate edges, hand-rolled temp writes, direct config reads), `sync-facts.mjs`, catalog/config consistency gates, CI |
| Behavior and contracts preserved | Frontend **325 passed**; harness serial **1246 passed / 0 failed / 21 ignored**; full app lib suite serial **1247 passed / 0 failed / 21 ignored**; MSVC check passes; architecture rules hold; config catalog gate 4/4 |

Open owner decisions (not blocking the completed batches):

- Mask variants (AG-009): 3/4/6 leading characters are user-visible; unifying
  is a product choice.
- Dead contract skeletons `error.rs` (structured AppError) and
  `fetch_strategy.rs` (fetch pipeline semantics) have no callers. They are
  deliberate design notes; deleting them is an owner decision, not a
  mechanical cleanup.
- `src/main.ts` remains a large composition root. The safe leaf extractions
  are done; the remaining sections (detection picker, account panels,
  settings, usage topology) each need UI acceptance and are future batches.

## AG-013 — Account identity views live in account_index.rs (2026-11-29)

- Problem: three enumerations re-walked the account stores. Two of them were
  the same question with different answers (cached first paint wants every
  configured card; snapshot identity retention wants the managed preview plus
  each bare family id), and the difference was only visible by reading both
  bodies.
- Change: `src-tauri/src/account_index.rs` owns the two identity views:
  `configured_card_ids` (all configured cards, with the Codex default
  dedupe) and `managed_identities` (id → identity, including bare family
  ids). `configured_extra_account_id_is_configured` and
  `is_extra_account_card_id` moved with them. The UI account-row list
  (`account_list_unlocked`) stays in `lib.rs` — it is a third shape (labels,
  masks, store provenance), not an identity view.
- Deliberate non-merge: folding the two views into one map would change which
  cards survive cached paint or account-switch filtering; they are documented
  as different questions, not unified by force.
- Evidence: MSVC check passes; app test build compiles; architecture rules
  hold; frontend suite **325 passed**; harness serial **1254 passed / 0
  failed / 21 ignored**.

## AG-012 — One config reader: config.rs (2026-11-29)

- Problem: `lib.rs` owned the whole config store (defaults, key allowlist,
  patch validation, atomic persist) while `providers/mod.rs` (two functions),
  `httpapi.rs` and `wsl.rs` re-parsed `config.json` themselves — four copies
  of BOM handling and the backup fallback, and httpapi had its own
  `refresh_minutes` with different zero handling.
- Change: `src-tauri/src/config.rs` owns `load_config_from`,
  `config_with_defaults`, `CONFIG_KEYS`, `apply_config_patch`,
  `persist_config_in`, `set_config_in` and `refresh_minutes_from`. It is
  directory-parameterized so it never calls `providers` (the composition root
  binds the real directory). The three external readers now call
  `config::load_config_from`; httpapi's local reader and refresh-minutes copy
  are deleted (0 now clamps to the same 1 minute everywhere).
- Kept in lib.rs: the commands (`get_config`, `set_config`), the
  `load_config`/`set_config_inner` directory bindings, and the tray-locale
  side effect — those are composition-root responsibilities.
- Gate: `parse-tests/src/config_consistency.rs` now reads `config.rs`;
  `architecture-rules.mjs` rejects `config_dir().join("config.json")` outside
  `config.rs` (other apps' configs and temp fixtures excluded).
- Evidence: config-consistency gate 4/4; MSVC check; app test build compiles;
  harness serial **1254 passed / 0 failed / 21 ignored**; the app-only config
  concurrency test runs against the extracted store.
- Remaining: AG-013 (three account-enumeration implementations).

## AG-010b — One atomic writer for every state file (2026-11-29)

- Problem: after AG-010a the account family used `state_file`, but ~20 other
  stores still hand-rolled `write(tmp) + rename`, half with a fixed
  `*.json.tmp` name that two writers could collide on, and `oauth` deleted the
  destination before renaming.
- Change:
  - `state_file` now exposes `write_bytes_atomic`, `write_json_atomic` and
    `write_private_json_atomic` (owner-only staging file for
    `onenewapi.json`). The Windows rename retry that
    `pricing_timeline` had locally moved into the writer, so every caller gets
    it.
  - Migrated: backup, keyvault (+ owner-only post-step), `persist_config_in`
    and the tray projection (lib.rs), meter samples, oauth (delete window
    removed), pricing overrides, pricing timeline, claude/codex/grok/kimi
    credential write-backs, sensenova, response-shape probes, rtk savings,
    search keys, skill usage, spend cache, spend history, One/New API store.
  - Deleted the local writers: `backup::write_bytes_atomic`, keyvault's
    `write_atomic` body, `CONFIG_TMP_SEQ`, pricing_timeline's nanos/retry
    block, One/New API's `write_private_then_replace`, and every inline
    temp+rename.
- Guard: `architecture-rules.mjs` now rejects `with_extension("json.tmp")`,
  `with_extension(format!("json.tmp…"))`, `backup.tmp` and
  `onenewapi.{}.tmp` anywhere outside `state_file.rs`.
- Evidence: `architecture rules hold` (8 rule tests); MSVC check passes; app
  test build compiles; harness serial **1254 passed / 0 failed / 21 ignored**;
  the app-only config-write concurrency test passes against the new writer.
- Behavior kept: best-effort writers still ignore errors; keyvault still
  restricts the final file to the owner; `onenewapi.json` still creates the
  staging file owner-only before writing.

## AG-010a / AG-011 — The last named cycle is broken by a state-file leaf (2026-11-29)

- Problem: `accounts` and `secretstore` imported each other; the only reason
  was the atomic JSON writer living in `accounts`. That writer was also the
  de-facto standard for 16 other stores.
- Change: `src-tauri/src/state_file.rs` owns `write_json_atomic` (unique
  temp name = pid + sequence, cleanup on failure, atomic replace) and the
  harness fault-injection seam. Every `accounts::write_json_atomic` caller
  (accounts, secretstore, antigravity/codex/cursor/login stores, usage
  history, backup, lib, qodercan) now imports the leaf; the `state_file` tests
  moved there, plus an overwrite test.
- Guard: `architecture-rules.mjs` rejects `secretstore -> crate::accounts`.
- Evidence: `architecture rules hold`; app test build compiles; harness
  serial **1254 passed / 0 failed / 21 ignored** (677 s on a loaded machine).
- Remaining: about a dozen hand-rolled `.json.tmp` writes outside the
  account family (spend, pricing, oauth, keyvault, pricing_timeline,
  providers/*) still bypass `state_file`; they are the rest of AG-010.

## AG-016 — Two real module cycles are broken (2026-11-29)

- Problem: `limits.rs` imported `httpapi::sanitize_text`, and `search_keys.rs`
  imported `keyvault::{mask_key, entry_id}`; both were genuine two-way module
  edges, not just type dependencies.
- Change: leaf modules `src-tauri/src/text_scrub.rs` (URL redaction) and
  `src-tauri/src/secret_identity.rs` (stable ids + the 6-head vault mask) own
  the shared primitives. `httpapi`, `limits`, `keyvault`, `keyvault_v3`,
  `searchquota` and `search_keys` all import the leaf. The moved tests follow
  their code; the two keyvault tests that asserted the mask/id moved too.
- Guard: `scripts/architecture-rules.mjs` now rejects
  `limits -> crate::httpapi` and `search_keys -> crate::keyvault`, with
  synthetic tests proving the scanner can fail.
- Evidence: `architecture rules hold`; architecture-rules tests 7 pass;
  harness serial **1253 passed / 0 failed / 21 ignored**; MSVC check passes;
  app test build compiles.
- Remaining: `accounts <-> secretstore` still needs the shared atomic
  state-file leaf (AG-010).

## AG-007 — Panel and popover plumbing move into window_shell.rs (2026-11-29)

- Problem: panel bounds persistence, panel-window construction, popover
  placement/scale/pin and nine window commands lived in `lib.rs`; the window
  event handler also poked the focus/auto-hide statics directly.
- Change: `src-tauri/src/window_shell.rs` owns the native window state.
  `lib.rs` keeps the tray/menu wiring and calls `pub(crate)` entry points
  (`ensure_panel_window`, `toggle_popover`, `toggle_popover_centered`,
  `dismiss_popover`, `schedule_panel_bounds_save`, `save_panel_bounds`). The
  focus bookkeeping is now `note_focus_gained`, `focus_gained_within` and
  `note_auto_hide`, so the event handler no longer touches the atomics.
  `now_ms` stays in the root as a shared helper.
- Evidence: `cargo +stable-x86_64-pc-windows-msvc check` passes; app lib tests
  serial **1254 passed / 0 failed / 21 ignored**; parse-tests serial **1253
  passed / 0 failed / 21 ignored**; `lib.rs` 6,600 → 6,210 lines.
- Not verified: tray clicks, Alt+2, resize/move persistence and the
  off-monitor restore are interactive behaviors; they need owner UI
  acceptance on the desktop. The bodies are moves, not rewrites.

## AG-008 — One/New API coordination moves into its provider module (2026-11-29)

- Problem: the family's mutation generations, config purge policy, cache
  renames and nine Tauri commands lived in `lib.rs`; the 19 One/New API tests
  were only reachable through the app crate's test build, so the policy had no
  harness coverage.
- Change: `src-tauri/src/providers/onenewapi/commands.rs` now owns
  - the harness-visible policy (`snapshot_ids`, `cached_id_is_configured`,
    `retain_current_results`, `MutationGuard` + generations,
    `purge_from_config`, `purge_restore_patch`, `purge_cards_coordinated`,
    `apply_zero_to_one_enable`, `after_site_save`);
  - the app-only effects adapter (`forget_key_ids`, config purge/restore,
    cache renames, `purge_cards`) and the nine command wrappers;
  - 19 moved tests plus 4 new ones (`snapshot_ids`, restore patch,
    `after_site_save`, generation edges).
- Interface: the refresh path now calls `commands::snapshot_generations`,
  `retain_current_results`, `mutation_generation` and `active_mutations`
  instead of touching the statics; `cached_usage` calls
  `commands::cached_id_is_configured`.
- Deliberate non-moves: 14 tests stay in `lib.rs` — 11 tray/updater/config
  tests, `card_is_disabled` and extra-account enumeration (both test other
  concepts), and the config concurrency test. Moving them would only relocate
  the composition root's tests, not One/New API policy.
- Evidence: parse-tests serial **1253 passed / 0 failed / 21 ignored** (was
  1242; +11 harness-visible tests); `cargo +stable-x86_64-pc-windows-msvc
  check` passes; the app test build compiles and the moved cache/config tests
  run **12/12** (`cargo test --lib providers::onenewapi::commands::cache_tests
  -- --test-threads=1`); `lib.rs` −1,090 lines (7.7k → 6.6k).
- Not verified: the Tauri commands were not exercised against a live window;
  their bodies are moves of the previous code and the registration paths
  compile under the real MSVC crate.

## AG-015 — Liquid-glass lens leaves main.ts (2026-11-29)

- Problem: the SDF displacement map, the canvas encoding, the `ResizeObserver`
  wiring and the settings toggle were one block inside `main.ts`; the map
  could not be tested without a canvas.
- Change: `src/liquidGlass.ts` owns `lensField` (pure RGBA bytes),
  `generateLensMap` (canvas adapter), `applyLens` and `applyGlass(enabled)`.
  `applyGlass` takes the boolean instead of reading `config`, so the
  `.then(applyGlass)` call site that used to receive a promise value is gone.
  `main.ts` −116 lines.
- Evidence: new `tests/liquid-glass.test.mjs` (4 vectors: RGBA shape/alpha,
  flat center, four rim directions, determinism); frontend suite **322
  passed**; `pnpm build` passes; demo bundle rebuilt and site tests 9 pass.
- Not verified here: the rendered refraction is visual; owner UI acceptance
  still applies.

## AG-005 — Import direction is machine-checked (2026-11-29)

- Problem: nothing stopped a leaf module (`src/ui/*`, `src/settings/*`, any
  top-level `src/*.ts`) from importing `src/main.ts`, and nothing stopped the
  Rust platform seam from importing crate modules. Both are exactly how the
  monolith re-entangles.
- Change: `scripts/architecture-rules.mjs` resolves every static, side-effect,
  re-export, `import()` and `require()` specifier and rejects a leaf → main
  edge; it rejects any `crate::` reference under `src-tauri/src/platform/`.
  `tests/architecture-rules.test.mjs` runs the real tree plus synthetic
  violations, so the scanner itself is proven to be able to fail. The platform
  self-reference now uses `super::` instead of `crate::platform::`.
- Evidence: `node scripts/architecture-rules.mjs` → "architecture rules hold";
  frontend suite **318 passed**; `pnpm build` passes; MSVC check passes;
  harness platform tests 10 passed.
- Note: the rule is structural, not a behavior test. It adds no allowlist
  because the tree is currently clean.

## AG-004 — Version and provider facts have one generator (2026-11-29)

- Problem: `src-tauri/Cargo.toml` stayed at 0.12.4 through the 0.13.0 release;
  `README.md` claimed 78 sources (and 72 in its summary), `README_EN.md` 71,
  while the catalog had 80. None of those copies were gated.
- Change: `scripts/sync-facts.mjs` treats `package.json` as the version
  authority and `src/providerCatalog.ts` as the provider authority; `--check`
  (default) fails on drift, `--write` regenerates the Cargo/tauri/facts
  versions and both README summaries/badges/lists. `tests/facts-consistency`
  runs the check in the normal suite.
- Reconciled: Cargo 0.12.4 → 0.13.0; both READMEs → 80 providers with the
  missing families added (OpenDesign, BibiGPT, ZCode, DeepL, SerpApi,
  Stability AI, OrcaTerm, speech iFlytek); `docs/project-facts.md` version and
  count lines.
- Evidence: `node scripts/sync-facts.mjs` → "facts agree"; frontend **312
  passed**; demo bundle rebuilt for the `main.ts` change and committed.
- Remaining: `docs/providers.md` and the per-provider README prose are still
  hand-written snapshots; only the names/counts are generated.

## AG-014 — Tooltip infrastructure leaves main.ts (2026-11-29)

- Problem: placement/clamp/scale policy for every fixed tip, the `title`
  upgrade and the `?` help cards were three blocks inside `main.ts`, and the
  placement math could only be tested through the DOM.
- Change: `src/ui/tooltips.ts` owns `tipPosition` (pure), `placeFixedTip`,
  `setupTooltips` and `setupHelpTips`. Callers pass the CSS zoom explicitly;
  the module no longer reaches into `main.ts`. The empty Appearance banner
  left behind by the old section order was moved to the code it describes.
- Evidence: new `tests/tooltips.test.mjs` (6 vectors: center, below, flip,
  both clamps, left offset, 1.25× zoom); frontend suite **309 passed**;
  `pnpm build` passes. `main.ts` −183 lines.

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
