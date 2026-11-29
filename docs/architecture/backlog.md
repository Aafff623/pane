# Architecture task pool

Status values: `open`, `in-progress`, `done`, `rejected`, `owner-required`.
Only batches that can be verified on this workstation enter `in-progress`.

| ID | Area | Problem | Batch shape | Risk | Status |
| --- | --- | --- | --- | --- | --- |
| AG-001 | Platform seam | `place_popover` in `lib.rs` called Win32 `SetWindowPos` directly; the seam guard only scanned `providers/`. | Add `platform::set_window_rect`, migrate the caller, widen the guard to the whole crate. | Low | done |
| AG-002 | Platform seam | Registry reads live in `legacy_autostart.rs` and `source_probe.rs`, outside `platform/`. | Narrow registry primitives behind `platform/`, migrate both callers, add `winreg` to the guard. | Medium | done |
| AG-003 | Frontend | `src/main.ts` is a 25.5k-line composition root. | Extract cohesive leaf sections one per batch behind explicit interfaces; never a big-bang split. | Medium | open |
| AG-004 | Contracts | Version and provider-count copies outside the release gate had drifted (Cargo.toml 0.12.4; READMEs claimed 71/72/78 for an 80-family catalog). | One `scripts/sync-facts.mjs` (check/write) plus a test; reconcile Cargo, both READMEs and the facts doc. | Low | done |
| AG-005 | Enforcement | No import-direction check between `src/main.ts`, `src/ui/*`, `src/settings/*`, `src-tauri/src/platform`. | A dependency-rule script plus a test, with an explicit allowlist. | Low | done |
| AG-006 | Rust commands | 39 OAuth/login command wrappers (lib.rs 5373-5612) are near-pure delegation, mixed into the composition root. | Move the triples into `login_commands.rs`; one generic helper for the CodeBuddy family. | Low | open |
| AG-007 | Rust commands | Panel/popover/window plumbing (lib.rs 6121-6564) is pure geometry/state. | Extract `window_shell.rs`, keep `pub(crate)` entry points used by tray/setup. | Medium-low | done |
| AG-008 | Rust commands | One/New API coordination and commands (lib.rs 1857-2219 + 5614-5759 + tests) are a module wearing composition-root clothes. | Move to `providers/onenewapi/commands.rs`; generation accessors become `pub(crate)`. | Medium-low | done |
| AG-009 | Rust duplication | Six secret masks with two divergent head formats (`accounts`, `keyvault`, `login_accounts`, `cursor_accounts`, `antigravity_accounts`, `codex_accounts`). | One leaf mask module; keep the vault's 6-head form as a named variant. | Low | owner-required — the variants are user-visible (3 vs 4 vs 6 leading characters); picking one is a product decision |
| AG-010 | Rust duplication | Atomic JSON write was hand-rolled in 13 modules with different failure behaviour. | Canonical writer in a leaf state-file module; migrate callers, keep the fault-injection seam. | Medium | done — `state_file.rs` is the only atomic writer (bytes/JSON/private variants), all 20 hand-rolled sites migrated, guard rejects new ones |
| AG-011 | Module cycle | `accounts <-> secretstore`, `keyvault <-> search_keys`, `httpapi <-> limits`. | Move the shared primitives down first (JSON store, mask/id, sanitize_text), then delete the upward edges. | Medium | done — all three edges removed and guarded |
| AG-016 | Module cycle | `limits` imported `httpapi::sanitize_text`; `search_keys` imported `keyvault::{mask_key, entry_id}`. | Leaf modules `text_scrub` and `secret_identity`; both sides import the leaf; guard the two edges. | Low | done |
| AG-012 | Rust duplication | Four independent config readers (`lib.rs`, `providers/mod.rs`, `httpapi.rs`, `wsl.rs`). | Extract the config store and route readers through it; update the text-based gate path. | Medium | done — `config.rs` owns load/defaults/keys/patch/persist; the three external readers use it; gate now reads `config.rs` |
| AG-013 | Rust duplication | Three account-store enumerations (`configured_extra_account_ids`, `account_list_unlocked`, `managed_snapshot_identities`). | One module owns the identity views with explicit semantics; the UI row list stays separate. | Medium | done — `account_index.rs` owns `configured_card_ids` and `managed_identities`; the UI row shape stays in lib and the semantic difference is documented |
| AG-014 | Frontend locality | Fixed-tip placement, the `title` upgrade and the `?` help cards lived inside the 25.5k-line `main.ts`. | Extract `src/ui/tooltips.ts`; make the placement math pure and pass the UI scale explicitly. | Low | done |
| AG-015 | Frontend locality | The liquid-glass SDF, canvas encoding and DOM wiring were one block in `main.ts` with no test seam. | Extract `src/liquidGlass.ts`; split the pure RGBA field from the canvas/DOM half. | Low | done |

## Owner decisions / deliberately deferred

- **AG-009** — six secret masks with different visible head lengths. Unifying
  changes what the user sees; waiting on the owner.
- **Dead contract skeletons** — `src-tauri/src/error.rs` (structured
  `AppError`) and `src-tauri/src/fetch_strategy.rs` (fetch-failure semantics)
  have no production callers. They are deliberate design notes, so deleting
  them is an owner decision rather than a mechanical cleanup.
- **AG-003 continuation** — `src/main.ts` is still the composition root. The
  low-coupling leaves are extracted (tooltips, liquid glass); the remaining
  large sections (first-run detection, account panels, settings, usage
  topology, changelog) are future batches that need owner UI acceptance.

## Candidate intake

New candidates are added here only after a real call-site count and a deletion
test. Theoretical abstractions stay out.
