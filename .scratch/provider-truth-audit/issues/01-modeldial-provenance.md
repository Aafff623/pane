# ModelDial provenance

Status: implemented on the audit branch.

- Read the live ModelDial subscription page and Skill/API on 2026-12-05.
- Keep only `kind=estimate` records with a token basis.
- Require explicit per-window binding; no automatic plan match.
- Show data date and sample count; reject data older than 45 days.
- Remove Team/Business Plus proxy and Enterprise USD-to-token conversion.
- Verify failure falls back to local projection or unknown.
