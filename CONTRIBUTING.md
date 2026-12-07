# Contributing

Thanks for caring about Pane! A few ground rules keep this easy for
everyone.

## Issues first

Open an issue before writing code — especially for new providers or
features. It saves you from building something that won't be merged.
Bug reports with reproduction steps are always welcome.

For Chat and Work handoffs, follow the [GitHub collaboration workflow](docs/agents/issue-tracker.md).

## Security issues

Never in public issues — use [SECURITY.md](SECURITY.md) (GitHub private
vulnerability reporting).

## Pull requests

- Keep PRs focused: one change per PR.
- Describe **what was happening** and **what this changes** in plain
  English; screenshots for anything visual.
- Provider PRs must follow the house rules: credentials are read only
  from where the official tool already stores them, and are sent only to
  that vendor's own API. Every new provider gets a section in
  [docs/providers.md](docs/providers.md) documenting exactly what it
  reads and calls.
- No telemetry, analytics SDKs, or "phone home" code — PRs adding any
  will be declined regardless of intent. The one deliberate,
  maintainer-shipped network call for app state is documented in
  [docs/privacy.md](docs/privacy.md): the update check (a plain GET for
  this project's release manifest; the hosting providers may log the
  request under their own privacy statements, and Pane stores nothing).
  Users' quotas, usage amounts, spend, and error text never leave their
  PC.
- No new dependencies without a stated reason.

## Building

```
npm install
npm run tauri dev     # run with hot reload (frontend)
npm run tauri build   # produce the installer
```

Rust changes need a rebuild + relaunch of the app — it's a long-lived
tray process.

## Releases

Pushing a `v*` tag builds and publishes the release through CI.
Release notes follow a fixed format — theme headline, a download
matrix table (system × architecture with real file sizes), and
`## 新增` / `## 变更` / `## 修复` sections. The full spec lives in
[docs/release-format.md](docs/release-format.md); `CHANGELOG.md` is the
single source of content and must be reconciled before tagging.
