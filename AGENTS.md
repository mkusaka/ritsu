# Working on Ritsu

- Write code, comments, documentation, and commits in English.
- Read docs/design.md, docs/plan.md and the latest docs/progress.md entry first.
- Read [how we work](docs/way-of-working.md) and [CONTRIBUTING.md](CONTRIBUTING.md) before choosing an approach. Follow [CI's push and landing instructions](docs/ci.md#before-pushing-and-landing).
- Use `python3 scripts/ir-debug.py SYMBOL` or `FILE:LINE:COL` as documented in [IR debugging](docs/ir-debug.md)
  to explain release cost sites, inlining, callers, and async state before changing hot code.
- Provision the environment once using README.md. Use `bash scripts/check.sh fast` for Ohm iteration.
- Report status changes to the integrator; do not edit docs/status.md unless assigned.
- Keep each commit independently reviewable. Update docs/progress.md at milestone boundaries with reproducible evidence, trust assumptions and the next open question. Distinguish model checks, executable proofs, tests and performance observations.
- When using the GitHub tree API, derive the base tree from the exact current head. Never infer the tree ID from a previous session. If no tree ID is available, reconstruct the full tracked snapshot from a verified inventory at that head. Check the resulting commit diff for unrelated changes before updating the ref.
