# Architecture governance

This directory is the working map for the architecture-de-entropy effort. It is
not product documentation: product vocabulary lives in `CONTEXT.md`, verified
engineering facts in `docs/project-facts.md`, and hard-to-reverse decisions in
`docs/adr/`.

Files:

- `map.md` — module map, dependency rules and the existing enforcement gates.
- `backlog.md` — the optimization task pool. One row per safe, reviewable batch.
- `progress.md` — what has actually landed, with baseline and batch evidence.

Rules for this effort:

1. Every batch closes a loop: baseline check → change → migrate every caller →
   delete the replaced implementation → independent review → full verification →
   a regression guard that can fail → record here.
2. Do not add an abstraction without a real consumer. Apply the deletion test:
   if deleting the layer only moves complexity to callers, it is not a module.
3. Preserve persisted shapes, wire fields and user-visible behavior unless a
   tested migration is part of the batch.
4. Batches run on `codex/arch-governance` in a separate worktree and stay
   unmerged until the owner accepts them. Releases, tags, pushes and merges keep
   the project's normal authorization gate.
