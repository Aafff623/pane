# Read-only Magpie routing in Total Spend

Target v0.13.7 · [Issue #123](https://github.com/Aafff623/pane/issues/123) · [Technical Spike](spike.md)

The Total Spend toolbar switches the card body to routing and restores the selected spend or RTK view when switched back. Harness filters come from Magpie's declared trace agent. A group uses its own ID or scoped ref, even when candidates span providers. Account rows inherit quota readings only from the matching Magpie candidate ID within that group.

The native adapter runs bounded, no-proxy, read-only requests to verified local Magpie listeners. The view shows disconnected, unsupported, missing and stopped states. Changing visibility stops refresh requests, and returning first reloads a full snapshot to recover deletions and Magpie restarts.

Acceptance covers concurrent sessions, fallback, retained-ID deletion, restart, missing response evidence and different quota units. Use a synthetic screenshot for GitHub. Validate a real Codex sample on the available host and record any pending second-Harness or platform checks.
