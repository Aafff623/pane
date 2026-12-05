# Issue tracker: GitHub

Chat researches the request, opens a GitHub Issue with scope, sources and
acceptance criteria, and reviews the resulting PR. Work reads the Issue and
comments through `gh` or GitHub MCP, validates assumptions in a technical
Spike, then creates a Spec and implementation tickets under `.scratch/`.
Link those artifacts to the Issue and include them in the development branch.

Work can commit and push its independent branch and open or update its linked
Draft PR without per-action approval. The PR records the implementation,
key decisions, tests, sanitized screenshots for UI work and unverified items.
Chat reads the branch, diff and evidence on GitHub and posts review feedback
on the PR. Work iterates on the same branch. ZIPs and standalone Markdown
attachments supplement that record when needed.

Use synthetic data for screenshots and fixtures. Keep credentials, private
account information and sensitive local configuration off GitHub. Owner
acceptance and explicit approval are required to merge to `main` or publish
a [release](../release-format.md).

## Conventions

- One feature per directory: `.scratch/<feature-slug>/`
- The spec is `.scratch/<feature-slug>/spec.md`
- Implementation issues are one file per ticket at `.scratch/<feature-slug>/issues/<NN>-<slug>.md`, numbered from `01` — never a single combined tickets file
- Triage state is recorded as a `Status:` line near the top of each issue file (see `triage-labels.md` for the role strings)
- Comments and conversation history append to the bottom of the file under a `## Comments` heading

## When a skill says "publish to the issue tracker"

Chat creates user-facing Issues on GitHub. Work writes scoped implementation
tickets under `.scratch/<feature-slug>/issues/` and links the parent Issue.

## When a skill says "fetch the relevant ticket"

Read the GitHub Issue and its comments for an Issue number or URL. Read the
referenced file for a `.scratch/` implementation ticket.

## Wayfinding operations

Used by `/wayfinder`. The **map** is a file with one **child** file per ticket.

- **Map**: `.scratch/<effort>/map.md` — the Notes / Decisions-so-far / Fog body.
- **Child ticket**: `.scratch/<effort>/issues/NN-<slug>.md`, numbered from `01`, with the question in the body. A `Type:` line records the ticket type (`research`/`prototype`/`grilling`/`task`); a `Status:` line records `claimed`/`resolved`.
- **Blocking**: a `Blocked by: NN, NN` line near the top. A ticket is unblocked when every file it lists is `resolved`.
- **Frontier**: scan `.scratch/<effort>/issues/` for files that are open, unblocked, and unclaimed; first by number wins.
- **Claim**: set `Status: claimed` and save before any work.
- **Resolve**: append the answer under an `## Answer` heading, set `Status: resolved`, then append a context pointer (gist + link) to the map's Decisions-so-far in `map.md`.

## Legacy state in this repo (pane)

The pre-Matt cross-session task board `TODO.md` (`T-0001`…`T-00xx` IDs, an
allocator comment, an optimistic-concurrency protocol) was **retired on
2026-10-11**. The owner archived it locally at
`temp/board-archive-20261011-TODO.md` (untracked) and migrated its one open
ticket into `.scratch/` (first ticket: `analytics-quota-dashboard`, formerly
`T-0005`). Do not recreate the board or mirror tracker issues onto it;
historical `T-XXXX` IDs cited by old handoff parcels stay valid as links only.

`.scratch/` is durable work state — tracked in Git, never ignored.
