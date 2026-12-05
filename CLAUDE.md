# Claude Code Project Entry

Read and follow the project rules in [`AGENTS.md`](AGENTS.md) — it is the
shared source for this project; do not create a second competing rule system
here. The canonical startup guide it points to is
[`docs/dev-startup.md`](docs/dev-startup.md); domain vocabulary lives in
[`CONTEXT.md`](CONTEXT.md) and verified engineering facts in
[`docs/project-facts.md`](docs/project-facts.md).

## Agent skills

### Issue tracker

Chat researches and reviews through GitHub. Work uses linked Draft PRs and
keeps Matt Pocock specs and implementation tickets under `.scratch/`.
See [the shared workflow](docs/agents/issue-tracker.md).

### Triage labels

The five canonical roles; label string = role name. See
`docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` + `docs/adr/` at the repo root. See
`docs/agents/domain.md`.
