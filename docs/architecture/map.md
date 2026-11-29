# Architecture map

Baseline: `08b9dfbb` (2026-11-29), v0.13.0. Counts are from that tree.

## Shape of the system

| Surface | Entry point | Notes |
| --- | --- | --- |
| Desktop frontend | `src/main.ts` (25.5k lines) | Composition root: state, rendering, DOM events, window-form switch. Already-extracted pure modules live in `src/*.ts` and `src/ui/`, `src/settings/`. |
| Desktop backend | `src-tauri/src/lib.rs` (5.7k lines after AG-006/AG-007/AG-008/AG-012/AG-013) | Tauri commands, managed state, snapshot cache, tray wiring. Domain modules sit next to it. |
| Account identity views | `src-tauri/src/account_index.rs` | Which cards exist for cached paint vs snapshot identity retention; the UI row list stays in lib. |
| App settings | `src-tauri/src/config.rs` | Directory-parameterized load/defaults/key allowlist/patch/persist; `lib.rs` binds the real config dir. |
| Window shell | `src-tauri/src/window_shell.rs` | Panel bounds, panel-window build, popover placement/scale/pin, window commands. |
| One/New API subsystem | `src-tauri/src/providers/onenewapi/` | Store, snapshot, billing, fingerprint and the command/policy module. |
| Provider layer | `src-tauri/src/providers/` | One module per family plus shared dispatch/catalog. |
| OS seam | `src-tauri/src/platform/` | The only place allowed to hold Win32 / Unix-specific knowledge (ADR 0002). |
| Website | `site/` | Next.js static export + Cloudflare Worker routes. |
| Contracts / gates | `parse-tests/`, `tests/`, `site/tests/`, `scripts/`, `.github/workflows/` | Cross-surface consistency is machine-checked. |

## Source-of-truth ownership

| Concept | Authority | Mirrors / copies | Guard |
| --- | --- | --- | --- |
| Provider family identity and shared fields | `src-tauri/src/provider_catalog.rs` | `src/providerCatalog.ts`, `src/providerVisuals.ts` | `parse-tests/src/catalog_consistency.rs` (family set, shared fields, descriptor contract, icon keys) |
| Frontend-persisted config keys | `CONFIG_KEYS` in `src-tauri/src/config.rs` | `FRONTEND_CONFIG_KEYS` in `src/main.ts` | `parse-tests/src/config_consistency.rs` |
| Refresh default | 5 minutes | Literals in `main.ts` + `lib.rs` seed/fallback | `config_consistency.rs` |
| Version | `package.json` | `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `site/src/content/facts.ts`, `CHANGELOG.md` | `scripts/sync-facts.mjs` (Cargo/tauri/facts regenerated; CHANGELOG must be authored) + `tests/facts-consistency.test.mjs` |
| Provider count / README list | `src/providerCatalog.ts` | `README.md`, `README_EN.md`, `site/src/content/facts.ts` | `scripts/sync-facts.mjs` regenerates the badges, counts and both lists |
| UI copy | `src/i18n.ts` | per-locale blocks | `tests/i18n-pairing.test.mjs` |
| Persisted state shapes | Rust structs + migrations | TS interfaces | `parse-tests/src/config_consistency.rs`, `recovery_consistency.rs`, module tests |
| Backend commands | `lib.rs` | frontend `invoke` call sites | type check only (no command-name contract test) |

## Dependency rules

1. `platform/` is the only module that may use `windows::`, `winreg::`,
   `std::os::windows::`, `extern "system"` or OS-specific path prefixes.
   Callers receive portable results and handle `None`/`false` by falling through.
2. Provider modules never touch OS APIs and never write persisted state directly;
   they return snapshots and let the caller publish/notify.
3. `src/ui/*` and `src/settings/*` are leaf modules: they may import pure helpers,
   but they must not import `src/main.ts`. The composition root imports them.
   Enforced by `scripts/architecture-rules.mjs`.
4. Shared cross-language data is generated or gated, never silently hand-copied.
5. A provider-specific branch in a shared file must delegate to
   `providers::<family>::` or carry `// provider-specific: <reason>`
   (`scripts/family-gatekeeper.mjs`, CI).

## Existing enforcement (do not duplicate)

| Gate | Where | Covers |
| --- | --- | --- |
| Frontend behavior suite | `pnpm test` (303 tests at baseline) | Source-text/AST and fake-DOM behavior tests for `main.ts` and `src/*` modules |
| Frontend build | `pnpm build` | `tsc --noEmit` + Vite bundle |
| Catalog consistency | `parse-tests` `catalog_consistency.rs` | Rust ↔ TS family/field/descriptor drift |
| Config consistency | `parse-tests` `config_consistency.rs` | Frontend keys vs `set_config`, refresh default |
| Platform seam | `parse-tests` (platform tests) | Direct Win32 (`use windows::` / `extern "system"` / `std::os::windows`) anywhere outside `platform/`; bare tokio console spawns outside `platform/` |
| Family gatekeeper | CI changed-lines job | Unjustified provider special-casing in shared files |
| Site contracts | `site && npm test` | Version/provider count, Worker routes, i18n pairing |
| Copied facts | `tests/facts-consistency.test.mjs` (`pnpm test`) | package/Cargo/tauri/site/CHANGELOG versions; catalog ↔ both README lists and site count |
| Import direction | `scripts/architecture-rules.mjs` + `tests/architecture-rules.test.mjs` | Leaf modules → `src/main.ts`; `platform/` → any `crate::` module; the three removed cycle edges (`limits→httpapi`, `search_keys→keyvault`, `secretstore→accounts`) |
| Config reader | `src-tauri/src/config.rs` | `config_dir().join("config.json")` outside `config.rs` (other apps and temp fixtures excluded) |
| Atomic state writes | `src-tauri/src/state_file.rs` | Unique temp name, atomic replace, Windows retry, cleanup, harness fault injection; bytes/JSON/owner-only variants. Every state writer uses it and the rules reject a new hand-rolled temp file |
| Rust unit tests | CI `src-tauri-tests` (serial) | 836+ tests that need the real Tauri runtime |
